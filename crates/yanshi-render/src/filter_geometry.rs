use super::parallel_row_bands;
use crate::buffer::Buffer;

#[allow(dead_code)]
pub(super) fn sample_edge_clamped(buffer: &Buffer, sx: i64, sy: i64) -> [f32; 4] {
    let (w, h) = (buffer.width() as i64, buffer.height() as i64);
    buffer.pixel(
        sx.clamp(0, w - 1).max(0) as u32,
        sy.clamp(0, h - 1).max(0) as u32,
    )
}

fn catmull_weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

#[inline]
pub(super) fn sample_catmull_rom_slice(
    pixels: &[f32],
    w: usize,
    h: usize,
    x: f32,
    y: f32,
) -> [f32; 4] {
    let xi = x.floor() as i64;
    let yi = y.floor() as i64;
    let (wx, wy) = (
        catmull_weights(x - xi as f32),
        catmull_weights(y - yi as f32),
    );
    let row_len = w * 4;
    if xi >= 1 && xi + 2 < w as i64 && yi >= 1 && yi + 2 < h as i64 {
        let base_x = (xi as usize - 1) * 4;
        let y0 = (yi as usize - 1) * row_len + base_x;
        return crate::simd::sample_catmull_rom_interior(pixels, y0, row_len, wx, wy);
    }
    let w_max = (w - 1) as i64;
    let h_max = (h - 1) as i64;
    let xs = [
        (xi - 1).clamp(0, w_max) as usize * 4,
        xi.clamp(0, w_max) as usize * 4,
        (xi + 1).clamp(0, w_max) as usize * 4,
        (xi + 2).clamp(0, w_max) as usize * 4,
    ];
    let ys = [
        (yi - 1).clamp(0, h_max) as usize * row_len,
        yi.clamp(0, h_max) as usize * row_len,
        (yi + 1).clamp(0, h_max) as usize * row_len,
        (yi + 2).clamp(0, h_max) as usize * row_len,
    ];
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let mut row_vals = [0.0f32; 4];
        for j in 0..4 {
            let r = &pixels[ys[j]..ys[j] + row_len];
            row_vals[j] = wx[0] * r[xs[0] + c]
                + wx[1] * r[xs[1] + c]
                + wx[2] * r[xs[2] + c]
                + wx[3] * r[xs[3] + c];
        }
        let v =
            wy[0] * row_vals[0] + wy[1] * row_vals[1] + wy[2] * row_vals[2] + wy[3] * row_vals[3];
        let p11 = pixels[ys[1] + xs[1] + c];
        let p12 = pixels[ys[1] + xs[2] + c];
        let p21 = pixels[ys[2] + xs[1] + c];
        let p22 = pixels[ys[2] + xs[2] + c];
        let lo = p11.min(p12).min(p21).min(p22);
        let hi = p11.max(p12).max(p21).max(p22);
        out[c] = v.clamp(lo, hi);
    }
    out[3] = out[3].clamp(0.0, 1.0);
    out[0] = out[0].max(0.0);
    out[1] = out[1].max(0.0);
    out[2] = out[2].max(0.0);
    out
}

/// **双三次采样**（预乘 RGBA 直接插值 + 2×2 内圈钳制）。
pub fn sample_catmull_rom(buffer: &Buffer, x: f32, y: f32) -> [f32; 4] {
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 {
        return [0.0; 4];
    }
    sample_catmull_rom_slice(buffer.pixels(), w, h, x, y)
}

/// **逆映射遍历器**：对输出画布每个像素用 `map` 求源坐标并采样写回。
pub fn warp_buffer(buffer: &mut Buffer, map: impl Fn(f32, f32) -> (f32, f32) + Sync) {
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    thread_local! {
        static WARP_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot = WARP_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    snapshot.clear();
    snapshot.extend_from_slice(buffer.pixels());
    struct WarpScratchGuard(Vec<f32>);
    impl Drop for WarpScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                WARP_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let guard = WarpScratchGuard(snapshot);
    let src_pixels: &[f32] = &guard.0;
    let (wu, hu) = (w as usize, h as usize);
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let row_len = wu * 4;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let fy = (y0 + ry) as f32;
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let (sx, sy) = map(x as f32, fy);
                let pixel = if sx < 0.0 || sy < 0.0 || sx > max_x || sy > max_y {
                    [0.0; 4]
                } else {
                    sample_catmull_rom_slice(src_pixels, wu, hu, sx, sy)
                };
                px.copy_from_slice(&pixel);
            }
        }
    });
}

#[derive(Debug, Clone, Copy)]
pub(super) struct UnitSquareToQuad {
    pub(super) a: f32,
    pub(super) b: f32,
    pub(super) c: f32,
    pub(super) d: f32,
    pub(super) e: f32,
    pub(super) f: f32,
    pub(super) g: f32,
    pub(super) h: f32,
}

impl UnitSquareToQuad {
    pub(super) fn map(&self, u: f32, v: f32) -> (f32, f32) {
        let den = self.g * u + self.h * v + 1.0;
        if den.abs() < 1e-9 {
            return (u, v);
        }
        (
            (self.a * u + self.b * v + self.c) / den,
            (self.d * u + self.e * v + self.f) / den,
        )
    }
}

pub(super) fn unit_square_to_quad(q: [[f32; 2]; 4]) -> Option<UnitSquareToQuad> {
    let (p0, p1, p2, p3) = (q[0], q[1], q[2], q[3]);
    let (d1x, d1y) = (p1[0] - p2[0], p1[1] - p2[1]);
    let (d2x, d2y) = (p3[0] - p2[0], p3[1] - p2[1]);
    let (sx, sy) = (
        (p0[0] - p1[0]) + (p2[0] - p3[0]),
        (p0[1] - p1[1]) + (p2[1] - p3[1]),
    );
    let den = d1x * d2y - d1y * d2x;
    if den.abs() < 1e-12 {
        return None;
    }
    let g = (sx * d2y - sy * d2x) / den;
    let h = (d1x * sy - d1y * sx) / den;
    Some(UnitSquareToQuad {
        a: p1[0] - p0[0] + g * p1[0],
        b: p3[0] - p0[0] + h * p3[0],
        c: p0[0],
        d: p1[1] - p0[1] + g * p1[1],
        e: p3[1] - p0[1] + h * p3[1],
        f: p0[1],
        g,
        h,
    })
}

/// 四边形凸校验（四顶点叉积同号；共线也拒 ✓）——透视四角拖拽的防呆（专家：约 5 行 ✓）。
pub fn quad_is_convex(q: [[f32; 2]; 4]) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() < 1e-9 {
            return false;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// 镜头参数（**手动滑杆**；数据库预留接口，首期不做 ✓）。
#[derive(Debug, Clone, Copy)]
pub struct LensParams {
    /// 径向畸变 k1（`r_src = r_dst·(1+k1·r²+k2·r⁴)`）。
    pub k1: f32,
    /// 径向畸变 k2。
    pub k2: f32,
    /// TCA：R 通道缩放系数（G 恒为 1）。
    pub tca_r: f32,
    /// TCA：B 通道缩放系数。
    pub tca_b: f32,
    /// 暗角强度（0..1；`gain = 1/(1+v1·r²+v2·r⁴)`，v1=2·s、v2=0.5·s）。
    pub vignette_strength: f32,
    /// 自动裁剪（默认开；越界填透明时按内接缩放）。
    pub auto_crop: bool,
}

impl Default for LensParams {
    fn default() -> Self {
        Self {
            k1: 0.0,
            k2: 0.0,
            tca_r: 1.0,
            tca_b: 1.0,
            vignette_strength: 0.0,
            auto_crop: true,
        }
    }
}

fn lens_normalized(x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let rmax = (cx * cx + cy * cy).sqrt().max(1e-9);
    let (nx, ny) = ((x - cx) / rmax, (y - cy) / rmax);
    (nx, ny, nx * nx + ny * ny)
}

pub(super) fn radial_distort(nx: f32, ny: f32, k1: f32, k2: f32) -> (f32, f32) {
    let r2 = nx * nx + ny * ny;
    let f = 1.0 + k1 * r2 + k2 * r2 * r2;
    (nx * f, ny * f)
}

fn geo_source_for(
    hom: Option<&UnitSquareToQuad>,
    lens: &LensParams,
    scale: f32,
    frame: (f32, f32),
    dx: f32,
    dy: f32,
) -> (f32, f32, f32) {
    let (wf, hf) = frame;
    let (u, v) = (0.5 + (dx / wf - 0.5) / scale, 0.5 + (dy / hf - 0.5) / scale);
    let (px, py) = match hom {
        Some(hom) => hom.map(u, v),
        None => (u * wf, v * hf),
    };
    let (_, _, r2) = lens_normalized(px, py, wf, hf);
    let (gx, gy) = if lens.k1 != 0.0 || lens.k2 != 0.0 {
        let (cx, cy) = (wf / 2.0, hf / 2.0);
        let (nx, ny, _) = lens_normalized(px, py, wf, hf);
        let (dnx, dny) = radial_distort(nx, ny, lens.k1, lens.k2);
        let rmax = (cx * cx + cy * cy).sqrt().max(1e-9);
        (cx + dnx * rmax, cy + dny * rmax)
    } else {
        (px, py)
    };
    (gx, gy, r2)
}

pub(super) fn geo_auto_crop_scale(
    quad: Option<[[f32; 2]; 4]>,
    lens: &LensParams,
    frame: (f32, f32),
) -> f32 {
    let (wf, hf) = frame;
    let mut scale = 1.0f32;
    if lens.auto_crop {
        if let Some(q) = quad {
            let edge = |i: usize, j: usize| {
                let (dx, dy) = (q[i][0] - q[j][0], q[i][1] - q[j][1]);
                (dx * dx + dy * dy).sqrt().max(1e-9)
            };
            let sx = (wf / edge(0, 1)).min(wf / edge(3, 2));
            let sy = (hf / edge(1, 2)).min(hf / edge(0, 3));
            scale = scale.max(sx.min(sy));
        }
        for (px, py) in [(0.0, 0.0), (wf, 0.0), (wf, hf), (0.0, hf)] {
            let (_, _, r2) = lens_normalized(px, py, wf, hf);
            scale = scale.max(1.0 + lens.k1 * r2 + lens.k2 * r2 * r2);
        }
        scale = scale.max(1.0);
    }
    scale
}

pub(super) fn merged_geo_warp(
    buffer: &mut Buffer,
    hom: Option<UnitSquareToQuad>,
    quad: Option<[[f32; 2]; 4]>,
    lens: &LensParams,
    canvas: (f64, f64),
) {
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    let frame = (canvas.0 as f32, canvas.1 as f32);
    let scale = geo_auto_crop_scale(quad, lens, frame);
    let (v1, v2) = (2.0 * lens.vignette_strength, 0.5 * lens.vignette_strength);
    let bbox = buffer.bbox();
    let (fox, foy) = (bbox.x as f32, bbox.y as f32);
    let (wu, hu) = (w as usize, h as usize);
    let hom_arr = hom.map(|h| [h.a, h.b, h.c, h.d, h.e, h.f, h.g, h.h]);
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    {
        let pixel_count = wu.saturating_mul(hu);
        let gpu = super::spatial_blur_gpu_cache()
            .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
            .as_ref();
        if let Some(gpu) = gpu {
            let min_px = if yanshi_gpu::spectral::allow_software_from_env() {
                1
            } else {
                yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
            };
            if pixel_count >= min_px
                && gpu
                    .apply_geo_warp(
                        buffer.pixels_mut(),
                        w,
                        h,
                        hom_arr,
                        lens.k1,
                        lens.k2,
                        lens.tca_r,
                        lens.tca_b,
                        v1,
                        v2,
                        scale,
                        frame.0,
                        frame.1,
                        fox,
                        foy,
                    )
                    .is_ok()
            {
                return;
            }
        }
    }
    thread_local! {
        static GEO_WARP_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot = GEO_WARP_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    snapshot.clear();
    snapshot.extend_from_slice(buffer.pixels());
    struct GeoScratchGuard(Vec<f32>);
    impl Drop for GeoScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                GEO_WARP_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let guard = GeoScratchGuard(snapshot);
    let src_pixels: &[f32] = &guard.0;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        crate::simd::merged_geo_warp_band(
            band, src_pixels, wu, hu, y0, hom_arr, lens.k1, lens.k2, lens.tca_r, lens.tca_b, v1,
            v2, scale, frame.0, frame.1, fox, foy,
        );
    });
}

/// **镜头校正**（手动参数；单次逆映射 ✓）。`k1/k2` 畸变、`tca_r/tca_b` 色差、
#[allow(clippy::too_many_arguments)]
pub fn lens_correction(
    buffer: &mut Buffer,
    k1: f32,
    k2: f32,
    tca_r: f32,
    tca_b: f32,
    vignette_strength: f32,
    auto_crop: bool,
    canvas: (f64, f64),
) {
    merged_geo_warp(
        buffer,
        None,
        None,
        &LensParams {
            k1,
            k2,
            tca_r,
            tca_b,
            vignette_strength,
            auto_crop,
        },
        canvas,
    );
}

/// **透视校正**（四角拖拽 MVP）。`quad` 为源四边形（顺序 q0..q3 对应矩形四角，
pub fn perspective_warp(
    buffer: &mut Buffer,
    quad: [[f32; 2]; 4],
    k1: f32,
    k2: f32,
    auto_crop: bool,
    canvas: (f64, f64),
) -> bool {
    if !quad_is_convex(quad) {
        return false;
    }
    let Some(hom) = unit_square_to_quad(quad) else {
        return false;
    };
    merged_geo_warp(
        buffer,
        Some(hom),
        Some(quad),
        &LensParams {
            k1,
            k2,
            auto_crop,
            ..LensParams::default()
        },
        canvas,
    );
    true
}

pub(super) fn geo_displacement_bound(
    hom: Option<&UnitSquareToQuad>,
    lens: &LensParams,
    scale: f32,
    frame: (f32, f32),
) -> u32 {
    let (wf, hf) = frame;
    if wf <= 0.0 || hf <= 0.0 {
        return 0;
    }
    let (cx, cy) = (wf / 2.0, hf / 2.0);
    let mut bound = 0.0f32;
    const GRID: u32 = 32;
    for iy in 0..=GRID {
        for ix in 0..=GRID {
            let (dx, dy) = (wf * ix as f32 / GRID as f32, hf * iy as f32 / GRID as f32);
            let (gx, gy, _) = geo_source_for(hom, lens, scale, frame, dx, dy);
            for (sx, sy) in [
                (gx, gy),
                (cx + (gx - cx) * lens.tca_r, cy + (gy - cy) * lens.tca_r),
                (cx + (gx - cx) * lens.tca_b, cy + (gy - cy) * lens.tca_b),
            ] {
                bound = bound.max((sx - dx).abs()).max((sy - dy).abs());
            }
        }
    }
    let cell = {
        let ca = wf / GRID as f32;
        let cb = hf / GRID as f32;
        (ca * ca + cb * cb).sqrt()
    };
    (bound + cell + 1.0).ceil() as u32
}

#[cfg(all(test, feature = "gpu", not(target_arch = "wasm32")))]
mod geo_warp_gpu_tests {
    use super::*;

    fn make_pattern(w: u32, h: u32) -> Buffer {
        let mut buf = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let a = if (x + y) % 9 == 0 { 0.75 } else { 1.0 };
                buf.pixels_mut()[idx] = ((x * 11 + y * 3) % 256) as f32 / 255.0 * a;
                buf.pixels_mut()[idx + 1] = ((x * 5 + y * 17) % 256) as f32 / 255.0 * a;
                buf.pixels_mut()[idx + 2] = ((x * 19 + y * 7) % 256) as f32 / 255.0 * a;
                buf.pixels_mut()[idx + 3] = a;
            }
        }
        buf
    }

    #[test]
    fn lens_correction_and_perspective_warp_gpu_match_cpu_simd() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 geo_warp GPU 一致性测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let canvas = (w as f64, h as f64);

        // 1. 镜头校正（畸变 + 色差 + 暗角）
        let mut lens_cpu = make_pattern(w, h);
        let mut lens_gpu = lens_cpu.clone();
        lens_correction(&mut lens_cpu, -0.15, 0.04, 1.01, 0.99, 0.25, false, canvas);
        let v1 = 2.0 * 0.25f32;
        let v2 = 0.5 * 0.25f32;
        gpu.apply_geo_warp(
            lens_gpu.pixels_mut(),
            w,
            h,
            None,
            -0.15,
            0.04,
            1.01,
            0.99,
            v1,
            v2,
            1.0,
            w as f32,
            h as f32,
            0.0,
            0.0,
        )
        .expect("GPU lens_correction failed");
        let err_lens = lens_cpu
            .pixels()
            .iter()
            .zip(lens_gpu.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            err_lens < 1e-4,
            "lens_correction GPU vs CPU SIMD mismatch: max_err={err_lens}"
        );

        // 2. 透视变形（单应性 + 畸变）
        let quad = [
            [4.0, 2.0],
            [w as f32 - 6.0, 5.0],
            [w as f32 - 3.0, h as f32 - 4.0],
            [2.0, h as f32 - 6.0],
        ];
        let mut persp_cpu = make_pattern(w, h);
        let mut persp_gpu = persp_cpu.clone();
        assert!(perspective_warp(
            &mut persp_cpu,
            quad,
            0.08,
            -0.02,
            false,
            canvas
        ));
        let hom = unit_square_to_quad(quad).expect("valid quad");
        gpu.apply_geo_warp(
            persp_gpu.pixels_mut(),
            w,
            h,
            Some([hom.a, hom.b, hom.c, hom.d, hom.e, hom.f, hom.g, hom.h]),
            0.08,
            -0.02,
            1.0,
            1.0,
            0.0,
            0.0,
            1.0,
            w as f32,
            h as f32,
            0.0,
            0.0,
        )
        .expect("GPU perspective_warp failed");
        let err_persp = persp_cpu
            .pixels()
            .iter()
            .zip(persp_gpu.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            err_persp < 1e-4,
            "perspective_warp GPU vs CPU SIMD mismatch: max_err={err_persp}"
        );
    }
}
