//! 纯原生 `yanshi-render` 毛笔 / 水彩 / 油画笔刷离屏画布桥接模块。
//!
//! 无需任何外部位图或第三方生图工具，直接调用偃师引擎自带的 `yanshi_render::Buffer`、
//! `BrushSpec`、`stamp_stroke_on` 与 `gaussian_blur`，并内置商业级国风绘画原语：
//! - 宣纸纤维与矿物颗粒肌理（`apply_xuan_paper_grain`）
//! - 泼墨青绿层峦山脉与斧劈皴肌理（`paint_ink_mountain_ridge`）
//! - 多频 fBm 流动云海烟岚（`paint_mist_sea`）
//! - 飞白枯笔/收尖书法笔触（`paint_tapered_calligraphy_stroke`）
//! - 抗锯齿渐变多边形与光影赛璐璐着色（`paint_filled_polygon_gradient`）
//! - 肌理月轮与柔和月晕（`paint_textured_moon`）

use std::path::Path;

use yanshi_render::brush::{BrushSpec, StrokeGeometry, StrokePoint, Symmetry};
use yanshi_render::color::{linear_premul_to_u8x4, srgb_to_linear, u8x4_to_linear_premul};
use yanshi_render::filter::gaussian_blur;
use yanshi_render::png::encode_png;
use yanshi_render::{stamp_stroke_on, Buffer};

use crate::keyframe::{AnimTrack, Transform2D};
use crate::timeline::{BlendMode, Track, TrackKind};

#[inline]
fn hash2(x: i32, y: i32, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ seed.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h >> 40) as f32) * (1.0 / 16_777_215.0)
}

#[inline]
fn smooth_noise(x: f32, y: f32, seed: u64) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy, seed);
    let b = hash2(ix + 1, iy, seed);
    let c = hash2(ix, iy + 1, seed);
    let d = hash2(ix + 1, iy + 1, seed);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

#[inline]
fn fbm(x: f32, y: f32, octaves: u32, seed: u64) -> f32 {
    let mut val = 0.0f32;
    let mut amp = 0.5f32;
    let mut freq = 1.0f32;
    let mut norm = 0.0f32;
    for o in 0..octaves {
        val += amp * smooth_noise(x * freq, y * freq, seed.wrapping_add(o as u64 * 97));
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    if norm > 0.0 { val / norm } else { 0.0 }
}

#[inline]
fn lerp_u8_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let u = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * u).round().clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * u).round().clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * u).round().clamp(0.0, 255.0) as u8,
        (a[3] as f32 + (b[3] as f32 - a[3] as f32) * u).round().clamp(0.0, 255.0) as u8,
    ]
}

/// 离屏原生笔刷画布（直接基于 `yanshi-render` 线性预乘 HDR `Buffer`）。
pub struct NativePaintCanvas {
    pub width: u32,
    pub height: u32,
    buffer: Buffer,
}

impl NativePaintCanvas {
    /// 创建透明离屏画布。
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            buffer: Buffer::new(0, 0, width, height),
        }
    }

    /// 用垂直渐变填充画布底色（常用于宣纸/天空/水雾底图）。
    pub fn fill_vertical_gradient(&mut self, top_rgba: [u8; 4], bottom_rgba: [u8; 4]) -> &mut Self {
        let h_denom = (self.height.saturating_sub(1)).max(1) as f32;
        for y in 0..self.height {
            let t = y as f32 / h_denom;
            let px = lerp_u8_rgba(top_rgba, bottom_rgba, t);
            let lin = u8x4_to_linear_premul(px);
            for x in 0..self.width {
                self.buffer.set_pixel(x, y, lin);
            }
        }
        self
    }

    /// 为画布叠加真实生宣纸纤维、矿物颜料颗粒与微茶渍晕染（彻底消除塑料渐变感）。
    pub fn apply_xuan_paper_grain(&mut self, strength: f32, seed: u64) -> &mut Self {
        let s = strength.clamp(0.0, 0.35);
        if s <= 1e-4 {
            return self;
        }
        for y in 0..self.height {
            let fy = y as f32;
            for x in 0..self.width {
                let fx = x as f32;
                let dst = self.buffer.pixel(x, y);
                if dst[3] <= 1e-4 {
                    continue;
                }
                // 细腻颗粒 + 横竖纤维 + 大尺度温润纸韵
                let fine = smooth_noise(fx * 0.45, fy * 0.45, seed) - 0.5;
                let fiber_h = smooth_noise(fx * 0.04, fy * 0.55, seed ^ 0xA1) - 0.5;
                let fiber_v = smooth_noise(fx * 0.55, fy * 0.04, seed ^ 0xB2) - 0.5;
                let wash = fbm(fx * 0.008, fy * 0.008, 3, seed ^ 0xC3) - 0.5;
                let delta = (fine * 0.38 + (fiber_h + fiber_v) * 0.24 + wash * 0.45) * s;
                let mul_r = (1.0 + delta * 1.05).clamp(0.65, 1.35);
                let mul_g = (1.0 + delta * 0.98).clamp(0.65, 1.35);
                let mul_b = (1.0 + delta * 0.85).clamp(0.65, 1.35);
                self.buffer.set_pixel(
                    x,
                    y,
                    [
                        (dst[0] * mul_r).max(0.0),
                        (dst[1] * mul_g).max(0.0),
                        (dst[2] * mul_b).max(0.0),
                        dst[3],
                    ],
                );
            }
        }
        self
    }

    /// 在画布上叠加柔和的径向光晕/月晕/水雾（源覆盖混合）。
    pub fn paint_radial_glow(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        color: [u8; 4],
    ) -> &mut Self {
        if radius <= 0.5 || color[3] == 0 {
            return self;
        }
        let x0 = ((cx - radius).floor().max(0.0)) as u32;
        let x1 = ((cx + radius).ceil().min(self.width as f32)) as u32;
        let y0 = ((cy - radius).floor().max(0.0)) as u32;
        let y1 = ((cy + radius).ceil().min(self.height as f32)) as u32;
        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        let max_a = color[3] as f32 / 255.0;
        let inv_r = 1.0 / radius;

        const FALLOFF_N: usize = 256;
        let mut falloff_lut = [0.0f32; FALLOFF_N];
        for (i, slot) in falloff_lut.iter_mut().enumerate() {
            let d2 = i as f32 / (FALLOFF_N - 1) as f32;
            *slot = max_a * (1.0 - d2).powf(2.6);
        }
        let lut_scale = (FALLOFF_N - 1) as f32;

        for y in y0..y1 {
            let dy = (y as f32 + 0.5 - cy) * inv_r;
            let dy2 = dy * dy;
            for x in x0..x1 {
                let dx = (x as f32 + 0.5 - cx) * inv_r;
                let d2 = dx * dx + dy2;
                if d2 >= 1.0 {
                    continue;
                }
                let idx_f = d2 * lut_scale;
                let i0 = idx_f as usize;
                let i1 = (i0 + 1).min(FALLOFF_N - 1);
                let frac = idx_f - i0 as f32;
                let a = falloff_lut[i0] + (falloff_lut[i1] - falloff_lut[i0]) * frac;
                let src = [lr * a, lg * a, lb * a, a];
                self.buffer.blend(x, y, src);
            }
        }
        self
    }

    /// 绘制带细腻月海肌理与柔光边缘的明月（替代单色扁平圆盘）。
    pub fn paint_textured_moon(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        core_color: [u8; 3],
        mare_color: [u8; 3],
        seed: u64,
    ) -> &mut Self {
        // 柔和多层次月晕（非糊成一团的黄球）
        self.paint_radial_glow(cx, cy, radius * 2.8, [core_color[0], core_color[1], core_color[2], 38])
            .paint_radial_glow(cx, cy, radius * 1.65, [core_color[0], core_color[1], core_color[2], 78]);

        let x0 = ((cx - radius - 2.0).floor().max(0.0)) as u32;
        let x1 = ((cx + radius + 2.0).ceil().min(self.width as f32)) as u32;
        let y0 = ((cy - radius - 2.0).floor().max(0.0)) as u32;
        let y1 = ((cy + radius + 2.0).ceil().min(self.height as f32)) as u32;

        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > radius + 1.2 {
                    continue;
                }
                let edge_aa = (radius + 0.8 - dist).clamp(0.0, 1.6) / 1.6;
                let nx = dx / radius;
                let ny = dy / radius;
                // 边缘轻微球面暗角 + 桂影月海 fBm
                let limb = (1.0 - (nx * nx + ny * ny).min(1.0) * 0.22).clamp(0.75, 1.0);
                let mare = ((fbm(nx * 2.6 + 4.1, ny * 2.6 - 1.7, 4, seed) - 0.48) * 2.2).clamp(0.0, 0.55);
                let r = (core_color[0] as f32 * (1.0 - mare) + mare_color[0] as f32 * mare) * limb;
                let g = (core_color[1] as f32 * (1.0 - mare) + mare_color[1] as f32 * mare) * limb;
                let b = (core_color[2] as f32 * (1.0 - mare) + mare_color[2] as f32 * mare) * limb;
                let lr = srgb_to_linear((r / 255.0).clamp(0.0, 1.0));
                let lg = srgb_to_linear((g / 255.0).clamp(0.0, 1.0));
                let lb = srgb_to_linear((b / 255.0).clamp(0.0, 1.0));
                self.buffer.blend(x, y, [lr * edge_aa, lg * edge_aa, lb * edge_aa, edge_aa]);
            }
        }
        self
    }

    /// 商业级国风水墨山脉层：分形峭壁轮廓 + 顶浓底淡空气透视晕染 + 斧劈皴/披麻皴山石肌理 + 阳面青绿/金光微染。
    #[allow(clippy::too_many_arguments)]
    pub fn paint_ink_mountain_ridge(
        &mut self,
        base_y: f32,
        amp_px: f32,
        crest_color: [u8; 3],
        mist_color: [u8; 3],
        sunlit_tint: [u8; 3],
        fade_height: f32,
        opacity: f32,
        seed: u64,
    ) -> &mut Self {
        let w = self.width as usize;
        let mut ridge_y = vec![base_y; w];
        let mut ridge_slope = vec![0.0f32; w];

        // 宋画构图山脊线：非对称主峰/客峰 + 开阔留白谷口 + 细腻峭壁棱角（杜绝均匀锯齿波）
        let main_peak_u = 0.18 + hash2(1, 3, seed) * 0.64;
        let sub_peak_u = if main_peak_u < 0.5 { 0.80 } else { 0.16 };
        for x in 0..w {
            let fx = x as f32;
            let u = fx / (w.max(1) as f32);
            let d_main = (u - main_peak_u) / 0.24;
            let d_sub = (u - sub_peak_u) / 0.20;
            let macro_env = (0.28 + 0.82 * (-d_main * d_main).exp() + 0.48 * (-d_sub * d_sub).exp()).clamp(0.22, 1.15);
            let n1 = fbm(fx * 0.0019, 0.35, 4, seed);
            let n2 = 1.0 - (fbm(fx * 0.0042, 1.7, 3, seed ^ 0x55) * 2.0 - 1.0).abs();
            let detail = fbm(fx * 0.011, 2.9, 2, seed ^ 0x77) * 0.12;
            let peak = ((n1 * 0.62 + n2 * n2 * 0.30 + detail) * macro_env).clamp(0.0, 1.15);
            ridge_y[x] = base_y - peak * amp_px;
        }
        for x in 1..w.saturating_sub(1) {
            ridge_slope[x] = (ridge_y[x + 1] - ridge_y[x - 1]) * 0.5;
        }

        let fade_h = fade_height.max(24.0);
        let max_a = opacity.clamp(0.05, 1.0);

        let global_y0 = ridge_y
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min)
            .floor()
            .max(2.0) as u32
            - 2;
        let global_y1 = (ridge_y
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max)
            + fade_h * 1.45)
            .ceil()
            .clamp(0.0, self.height as f32) as u32;
        let max_depth = fade_h * 1.45;
        let inv_fade_h = 1.0 / fade_h;

        // 按行主序扫描写入画布缓冲，消除原先列主序跨行 stride 造成的缓存抖动
        for y in global_y0..global_y1 {
            let fy = y as f32 + 0.5;
            for x in 0..self.width {
                let ry = ridge_y[x as usize];
                let depth = fy - ry;
                if depth < -1.2 || depth > max_depth {
                    continue;
                }
                let slope = ridge_slope[x as usize];
                let aa = ((depth + 1.0) * 0.7).clamp(0.0, 1.0);
                // 山脊线处墨色最浓，向下经 fBm 雾气自然融入山岚
                let mist_noise = fbm(x as f32 * 0.011, fy * 0.014, 3, seed ^ 0x99);
                let t_depth = ((depth + (mist_noise - 0.5) * 42.0) * inv_fade_h).clamp(0.0, 1.0);
                let mist_fade = (1.0 - t_depth).powf(1.45);
                let a = aa * max_a * (0.12 + 0.88 * mist_fade);
                if a <= 0.004 {
                    continue;
                }

                // 斧劈皴斜向肌理（沿山坡走向产生干湿浓淡）
                let cunfa_u = x as f32 * 0.022 + fy * 0.012 * if slope >= 0.0 { 1.0 } else { -1.0 };
                let cunfa = fbm(cunfa_u, fy * 0.036, 3, seed ^ 0xD4);
                let ridge_rim = (1.0 - (depth * (1.0 / 18.0)).clamp(0.0, 1.0)).powi(2);
                // 阳面微受天光，阴面沉着墨韵
                let sunlit = ((-slope * 0.35).clamp(0.0, 1.0) * (1.0 - t_depth * 0.7) * 0.35).clamp(0.0, 0.35);
                let dark_accent = (cunfa - 0.46).clamp(-0.25, 0.32) * (1.0 - t_depth * 0.65);

                let m_w = t_depth * 0.72;
                let c_w = 1.0 - m_w;
                let base_r = crest_color[0] as f32 * c_w + mist_color[0] as f32 * m_w;
                let base_g = crest_color[1] as f32 * c_w + mist_color[1] as f32 * m_w;
                let base_b = crest_color[2] as f32 * c_w + mist_color[2] as f32 * m_w;
                let shade_mul = 1.0 - dark_accent - ridge_rim * 0.14;
                let inv_sun = 1.0 - sunlit;

                let r = (base_r * inv_sun + sunlit_tint[0] as f32 * sunlit) * shade_mul;
                let g = (base_g * inv_sun + sunlit_tint[1] as f32 * sunlit) * shade_mul;
                let b = (base_b * inv_sun + sunlit_tint[2] as f32 * sunlit) * shade_mul;

                let lr = srgb_to_linear((r * (1.0 / 255.0)).clamp(0.0, 1.0));
                let lg = srgb_to_linear((g * (1.0 / 255.0)).clamp(0.0, 1.0));
                let lb = srgb_to_linear((b * (1.0 / 255.0)).clamp(0.0, 1.0));
                self.buffer.blend(x, y, [lr * a, lg * a, lb * a, a]);
            }
        }
        self
    }

    /// 绘制多频 fBm 流动山谷云海/烟岚（自然丝缕云气，杜绝横条模糊色带）。
    pub fn paint_mist_sea(
        &mut self,
        y_center: f32,
        half_height: f32,
        color: [u8; 4],
        seed: u64,
    ) -> &mut Self {
        if half_height <= 1.0 || color[3] == 0 {
            return self;
        }
        let y0 = ((y_center - half_height).floor().max(0.0)) as u32;
        let y1 = ((y_center + half_height).ceil().min(self.height as f32)) as u32;
        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        let max_a = color[3] as f32 / 255.0;

        for y in y0..y1 {
            let dy = ((y as f32 + 0.5 - y_center) / half_height).abs().clamp(0.0, 1.0);
            let v_env = (1.0 - dy * dy).powf(1.8);
            for x in 0..self.width {
                let fx = x as f32;
                let fy = y as f32;
                let warp = (fbm(fx * 0.004, fy * 0.012, 3, seed) - 0.5) * 45.0;
                let cloud = fbm((fx + warp) * 0.0055, fy * 0.022, 4, seed ^ 0x33);
                let density = ((cloud - 0.34) * 2.1).clamp(0.0, 1.0);
                let a = max_a * v_env * density;
                if a > 0.003 {
                    self.buffer.blend(x, y, [lr * a, lg * a, lb * a, a]);
                }
            }
        }
        self
    }

    /// 抗锯齿渐变多边形填充（2x2 超采样，适合赛璐璐明暗衣褶、光翼、山岩与角色精绘部件）。
    pub fn paint_filled_polygon_gradient(
        &mut self,
        points: &[[f32; 2]],
        top_color: [u8; 4],
        bottom_color: [u8; 4],
    ) -> &mut Self {
        if points.len() < 3 {
            return self;
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &[px, py] in points {
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }
        let ix0 = (min_x.floor() as i32).max(0) as u32;
        let ix1 = ((max_x.ceil() as i32 + 1).min(self.width as i32)).max(0) as u32;
        let iy0 = (min_y.floor() as i32).max(0) as u32;
        let iy1 = ((max_y.ceil() as i32 + 1).min(self.height as i32)).max(0) as u32;
        let span_y = (max_y - min_y).max(1.0);
        let n = points.len();

        if ix0 >= ix1 || iy0 >= iy1 {
            return self;
        }
        let span_w = (ix1 - ix0) as usize;
        let mut cov_row = vec![0u8; span_w];
        let mut xs: Vec<f32> = Vec::with_capacity(n);
        let ix0_f = ix0 as f32;

        // 2×2 超采样扫描线求交填充
        for y in iy0..iy1 {
            let t = ((y as f32 + 0.5 - min_y) / span_y).clamp(0.0, 1.0);
            let col = lerp_u8_rgba(top_color, bottom_color, t);
            if col[3] == 0 {
                continue;
            }
            cov_row.fill(0);
            for &sy in &[0.25f32, 0.75f32] {
                let py = y as f32 + sy;
                xs.clear();
                let mut j = n - 1;
                for i in 0..n {
                    let yi = points[i][1];
                    let yj = points[j][1];
                    if (yi > py) != (yj > py) {
                        let xi = points[i][0];
                        let xj = points[j][0];
                        xs.push((xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
                    }
                    j = i;
                }
                if xs.len() < 2 {
                    continue;
                }
                xs.sort_unstable_by(|a, b| a.total_cmp(b));
                let mut k = 0;
                while k + 1 < xs.len() {
                    let xl = xs[k];
                    let xr = xs[k + 1];
                    let s0 = (xl - 0.25 - ix0_f).ceil().max(0.0) as usize;
                    let e0 = (xr - 0.25 - ix0_f).ceil().clamp(0.0, span_w as f32) as usize;
                    for c in &mut cov_row[s0.min(span_w)..e0] {
                        *c += 1;
                    }
                    let s1 = (xl - 0.75 - ix0_f).ceil().max(0.0) as usize;
                    let e1 = (xr - 0.75 - ix0_f).ceil().clamp(0.0, span_w as f32) as usize;
                    for c in &mut cov_row[s1.min(span_w)..e1] {
                        *c += 1;
                    }
                    k += 2;
                }
            }
            let lr = srgb_to_linear(col[0] as f32 / 255.0);
            let lg = srgb_to_linear(col[1] as f32 / 255.0);
            let lb = srgb_to_linear(col[2] as f32 / 255.0);
            let base_a = col[3] as f32 / 255.0;
            for (dx, &hits) in cov_row.iter().enumerate() {
                if hits > 0 {
                    let a = base_a * (hits as f32 * 0.25);
                    self.buffer.blend(ix0 + dx as u32, y, [lr * a, lg * a, lb * a, a]);
                }
            }
        }
        self
    }

    /// 真正带锐利起笔/收锋与飞白枯笔肌理的书法毛笔笔触（适用于竹叶、剑意、衣纹勾线与发丝）。
    pub fn paint_tapered_calligraphy_stroke(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        max_width: f32,
        opacity: f32,
        dry_brush: f32,
        seed: u64,
    ) -> &mut Self {
        if points.len() < 2 {
            return self;
        }
        // 高密度 Catmull-Rom / 折线细分，沿弧长绘制可变宽锐利笔锋 + 飞白微丝
        let mut dense: Vec<[f32; 3]> = Vec::new();
        for seg in points.windows(2) {
            let p0 = seg[0];
            let p1 = seg[1];
            let dist = ((p1[0] - p0[0]).hypot(p1[1] - p0[1])).max(1.0);
            let steps = (dist * 1.5).ceil() as usize;
            for s in 0..steps {
                let u = s as f32 / steps as f32;
                dense.push([
                    p0[0] + (p1[0] - p0[0]) * u,
                    p0[1] + (p1[1] - p0[1]) * u,
                    p0[2] + (p1[2] - p0[2]) * u,
                ]);
            }
        }
        dense.push(*points.last().unwrap());

        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        let max_a = opacity.clamp(0.02, 1.0);
        let dry = dry_brush.clamp(0.0, 0.85);
        let total = (dense.len().saturating_sub(1)).max(1) as f32;

        for (i, &[cx, cy, press]) in dense.iter().enumerate() {
            let t = i as f32 / total;
            let rad = (max_width * 0.5 * press.clamp(0.03, 1.2)).max(0.5);
            let x0 = ((cx - rad - 1.0).floor().max(0.0)) as u32;
            let x1 = ((cx + rad + 1.0).ceil().min(self.width as f32)) as u32;
            let y0 = ((cy - rad - 1.0).floor().max(0.0)) as u32;
            let y1 = ((cy + rad + 1.0).ceil().min(self.height as f32)) as u32;
            for y in y0..y1 {
                let dy = y as f32 + 0.5 - cy;
                for x in x0..x1 {
                    let dx = x as f32 + 0.5 - cx;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d > rad + 0.8 {
                        continue;
                    }
                    let edge = ((rad + 0.6 - d) / 1.1).clamp(0.0, 1.0);
                    let bristle = if dry > 0.01 {
                        let n = smooth_noise(x as f32 * 0.35 + t * 8.0, y as f32 * 0.35, seed);
                        let streak = (n - dry * 0.55) / (1.0 - dry * 0.45).max(0.15);
                        streak.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let a = (max_a * edge * bristle * 0.42).clamp(0.0, 0.95);
                    if a > 0.004 {
                        self.buffer.blend(x, y, [lr * a, lg * a, lb * a, a]);
                    }
                }
            }
        }
        self
    }


    /// 齐白石生宣湿墨晕染团块（自带毛细扩散边缘与水痕色素环，专用于泼墨荷叶、没骨红莲与写意青蛙）。
    #[allow(clippy::too_many_arguments)]
    pub fn paint_wet_ink_blotch(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        rot_deg: f32,
        center_color: [u8; 3],
        edge_color: [u8; 3],
        opacity: f32,
        seed: u64,
    ) -> &mut Self {
        if rx <= 1.0 || ry <= 1.0 || opacity <= 0.005 {
            return self;
        }
        let rad = rot_deg.to_radians();
        let (sin_r, cos_r) = rad.sin_cos();
        let pad = rx.max(ry) * 1.45;
        let x0 = ((cx - pad).floor().max(0.0)) as u32;
        let x1 = ((cx + pad).ceil().min(self.width as f32)) as u32;
        let y0 = ((cy - pad).floor().max(0.0)) as u32;
        let y1 = ((cy + pad).ceil().min(self.height as f32)) as u32;
        let max_a = opacity.clamp(0.01, 1.0);

        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let lx = dx * cos_r + dy * sin_r;
                let ly = -dx * sin_r + dy * cos_r;
                let nx = lx / rx;
                let ny = ly / ry;
                // 有机毛细边缘扰动（生宣纸吸水不规则渗化）
                let ang = ny.atan2(nx);
                let edge_warp = (fbm(ang.cos() * 1.8 + 3.1, ang.sin() * 1.8 - 2.3, 3, seed) - 0.5) * 0.34;
                let fine_bleed = (fbm(x as f32 * 0.06, y as f32 * 0.06, 3, seed ^ 0x41) - 0.5) * 0.16;
                let dist = (nx * nx + ny * ny).sqrt() + edge_warp + fine_bleed;
                if dist > 1.12 {
                    continue;
                }
                let soft_edge = ((1.08 - dist) / 0.16).clamp(0.0, 1.0);
                // 真实水彩/水墨“水痕效应”：中心微透亮，边缘 0.72..0.98 处色素略微聚积加深
                let water_ring = (1.0 - ((dist - 0.84) / 0.18).abs().clamp(0.0, 1.0)).powf(1.6) * 0.38;
                let internal_wash = fbm(x as f32 * 0.024, y as f32 * 0.024, 3, seed ^ 0x79);
                let mix_edge = (dist.clamp(0.0, 1.0) * 0.65 + water_ring).clamp(0.0, 1.0);

                let r = center_color[0] as f32 * (1.0 - mix_edge) + edge_color[0] as f32 * mix_edge;
                let g = center_color[1] as f32 * (1.0 - mix_edge) + edge_color[1] as f32 * mix_edge;
                let b = center_color[2] as f32 * (1.0 - mix_edge) + edge_color[2] as f32 * mix_edge;
                let density = (0.72 + internal_wash * 0.34 + water_ring * 0.45).clamp(0.25, 1.25);
                let a = (max_a * soft_edge * density).clamp(0.0, 0.96);
                if a > 0.004 {
                    let lr = srgb_to_linear((r / 255.0).clamp(0.0, 1.0));
                    let lg = srgb_to_linear((g / 255.0).clamp(0.0, 1.0));
                    let lb = srgb_to_linear((b / 255.0).clamp(0.0, 1.0));
                    self.buffer.blend(x, y, [lr * a, lg * a, lb * a, a]);
                }
            }
        }
        self
    }

    /// 狂草/《雾山五行》飞溅墨点与干笔爆墨颗粒。
    pub fn paint_ink_splatter(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        count: u32,
        color: [u8; 3],
        seed: u64,
    ) -> &mut Self {
        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        for i in 0..count {
            let h1 = hash2(i as i32, 11, seed);
            let h2 = hash2(i as i32, 23, seed);
            let h3 = hash2(i as i32, 37, seed);
            let ang = h1 * std::f32::consts::TAU;
            let dist = radius * h2.powf(0.65);
            let px = cx + ang.cos() * dist;
            let py = cy + ang.sin() * dist;
            let dot_r = 1.2 + h3 * h3 * 6.5;
            let x0 = ((px - dot_r - 1.0).floor().max(0.0)) as u32;
            let x1 = ((px + dot_r + 1.0).ceil().min(self.width as f32)) as u32;
            let y0 = ((py - dot_r - 1.0).floor().max(0.0)) as u32;
            let y1 = ((py + dot_r + 1.0).ceil().min(self.height as f32)) as u32;
            for y in y0..y1 {
                let dy = y as f32 + 0.5 - py;
                for x in x0..x1 {
                    let dx = x as f32 + 0.5 - px;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d <= dot_r + 0.8 {
                        let a = ((dot_r + 0.5 - d) / 1.0).clamp(0.0, 1.0) * (0.65 + 0.35 * h3);
                        self.buffer.blend(x, y, [lr * a, lg * a, lb * a, a]);
                    }
                }
            }
        }
        self
    }

    /// 重彩火焰/灵气笔触（外焰朱红 -> 中焰炽金 -> 内核白炽，适用于《雾山五行》火行特效与重彩刀气）。
    pub fn paint_flame_ribbon(
        &mut self,
        points: &[[f32; 3]],
        edge_color: [u8; 3],
        mid_color: [u8; 3],
        core_color: [u8; 3],
        max_width: f32,
        seed: u64,
    ) -> &mut Self {
        self.paint_tapered_calligraphy_stroke(points, edge_color, max_width, 0.78, 0.38, seed)
            .paint_tapered_calligraphy_stroke(points, mid_color, max_width * 0.62, 0.88, 0.22, seed ^ 0x19)
            .paint_tapered_calligraphy_stroke(points, core_color, max_width * 0.28, 0.96, 0.05, seed ^ 0x2A)
    }

    /// 用原生毛笔（焦墨/浓墨/枯笔）沿 `[x, y, pressure]` 路径绘制笔触。
    pub fn paint_ink_stroke(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        hardness: f32,
        seed: u64,
    ) -> &mut Self {
        self.stamp_native_brush(
            points,
            color,
            size,
            opacity,
            0.92,
            hardness.clamp(0.15, 0.95),
            0.08,
            0.4,
            seed,
        )
    }

    /// 用原生水彩/宣纸泼墨笔刷绘制柔和晕染笔触（低硬度 + 低流量 + 适度抖动）。
    pub fn paint_watercolor_wash(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        seed: u64,
    ) -> &mut Self {
        self.stamp_native_brush(points, color, size, opacity, 0.35, 0.10, 0.14, 4.5, seed)
    }

    /// 用原生油画厚涂笔刷绘制带肌理的笔触。
    pub fn paint_oil_stroke(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        seed: u64,
    ) -> &mut Self {
        self.stamp_native_brush(points, color, size, opacity, 0.85, 0.72, 0.07, 1.8, seed)
    }

    #[allow(clippy::too_many_arguments)]
    fn stamp_native_brush(
        &mut self,
        points: &[[f32; 3]],
        color: [u8; 3],
        size: f32,
        opacity: f32,
        flow: f32,
        hardness: f32,
        spacing: f32,
        jitter_px: f32,
        seed: u64,
    ) -> &mut Self {
        if points.len() < 2 {
            return self;
        }
        let geom = StrokeGeometry {
            points: points
                .iter()
                .map(|p| StrokePoint {
                    x: p[0] as f64,
                    y: p[1] as f64,
                    pressure: p[2].clamp(0.05, 1.0) as f64,
                })
                .collect(),
            smooth: true,
        };
        let lr = srgb_to_linear(color[0] as f32 / 255.0);
        let lg = srgb_to_linear(color[1] as f32 / 255.0);
        let lb = srgb_to_linear(color[2] as f32 / 255.0);
        let mut spec = BrushSpec::default();
        spec.color = [lr, lg, lb, 1.0];
        spec.size = size.max(1.0) as f64;
        spec.opacity = opacity.clamp(0.01, 1.0) as f64;
        spec.flow = flow.clamp(0.05, 1.0) as f64;
        spec.hardness = hardness.clamp(0.05, 1.0) as f64;
        spec.spacing = spacing.clamp(0.03, 1.0) as f64;
        spec.jitter = jitter_px.max(0.0) as f64;
        spec.pressure_size = true;
        spec.min_size_ratio = 0.18;
        spec.seed = seed;
        spec.symmetry = Symmetry::None;
        stamp_stroke_on(&mut self.buffer, &spec, &geom, (self.width, self.height));
        self
    }

    /// 对当前原生画布执行原生高斯模糊（适合远景空气透视或水彩湿边晕散）。
    pub fn blur(&mut self, sigma: f32) -> &mut Self {
        if sigma > 0.25 {
            gaussian_blur(&mut self.buffer, sigma);
        }
        self
    }

    /// 导出为 sRGB RGBA8 字节数组。
    #[must_use]
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; (self.width as usize) * (self.height as usize) * 4];
        for y in 0..self.height {
            for x in 0..self.width {
                let px = linear_premul_to_u8x4(self.buffer.pixel(x, y));
                let idx = ((y * self.width + x) * 4) as usize;
                out[idx..idx + 4].copy_from_slice(&px);
            }
        }
        out
    }

    /// 将当前原生画布保存为 PNG 文件（供时间轴 `TrackKind::BitmapRgba` 或外部检视复用）。
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
        }
        let rgba = self.to_rgba8();
        let png_bytes = encode_png(self.width, self.height, &rgba)
            .ok_or_else(|| "encode_png failed for NativePaintCanvas".to_string())?;
        std::fs::write(p, png_bytes).map_err(|e| format!("write png {}: {e}", p.display()))
    }

    /// 一键将原生笔刷画布物化为磁盘 PNG 并构造对应 `TrackKind::BitmapRgba` 轨道。
    pub fn to_bitmap_track(
        &self,
        id: impl Into<String>,
        z_index: i32,
        png_path: impl AsRef<Path>,
        blend_mode: BlendMode,
        opacity: f32,
    ) -> Result<Track, String> {
        let p = png_path.as_ref();
        self.save_png(p)?;
        let id_s = id.into();
        Ok(Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode,
            transform: AnimTrack::constant(Transform2D {
                opacity: opacity.clamp(0.0, 1.0),
                ..Default::default()
            }),
            content: TrackKind::BitmapRgba {
                width: self.width,
                height: self.height,
                rgba_b64: String::new(),
                file_path: Some(p.to_string_lossy().into_owned()),
                source_layer_id: None,
            },
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_paint_canvas_stamps_ink_and_watercolor_strokes() {
        let mut canvas = NativePaintCanvas::new(160, 120);
        canvas
            .fill_vertical_gradient([245, 240, 228, 255], [228, 220, 204, 255])
            .apply_xuan_paper_grain(0.12, 7)
            .paint_ink_mountain_ridge(
                95.0,
                48.0,
                [42, 68, 76],
                [224, 222, 210],
                [235, 210, 165],
                55.0,
                0.9,
                13,
            )
            .paint_mist_sea(98.0, 22.0, [242, 240, 232, 160], 29)
            .paint_tapered_calligraphy_stroke(
                &[[30.0, 95.0, 0.25], [80.0, 42.0, 0.95], [130.0, 76.0, 0.12]],
                [24, 28, 34],
                10.0,
                0.92,
                0.35,
                22,
            );
        let rgba = canvas.to_rgba8();
        assert_eq!(rgba.len(), 160 * 120 * 4);
        let corner_luma = rgba[0] as u32 + rgba[1] as u32 + rgba[2] as u32;
        let center_idx = ((68 * 160 + 80) * 4) as usize;
        let center_luma =
            rgba[center_idx] as u32 + rgba[center_idx + 1] as u32 + rgba[center_idx + 2] as u32;
        assert!(
            center_luma < corner_luma,
            "expected native brush mountain & strokes to darken canvas center ({center_luma} vs {corner_luma})"
        );
    }
}
