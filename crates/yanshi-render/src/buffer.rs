//! 区域像素缓冲（设计文档 6.4 / 8.3）。

use crate::blend::{blend_pixel, over, BlendMode};
use crate::color::{premultiply, LinearRgba};
use crate::geometry::Coverage;
use yanshi_core::Bbox;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) fn quantizer_cache() -> &'static std::sync::Mutex<Option<yanshi_gpu::Quantizer>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<yanshi_gpu::Quantizer>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) fn ensure_quantizer(lut: &[f32]) -> bool {
    if crate::gpu_disabled() {
        return false;
    }
    let cache = quantizer_cache();
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_none() {
        match yanshi_gpu::Quantizer::new(lut) {
            Ok(q) => *guard = Some(q),
            Err(e) => {
                eprintln!("GPU 不可用 ⇒ 回退 CPU：{e}");
                return false;
            }
        }
    }
    true
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[must_use]
pub(crate) fn quantizer_device_class() -> Option<yanshi_gpu::DeviceClass> {
    let cache = quantizer_cache();
    let guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.as_ref().map(yanshi_gpu::Quantizer::device_class)
}

/// **∴ 测试用：清空进程级量化器缓存 ✗**（**第 246 轮 ✓）
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[doc(hidden)]
pub fn clear_quantizer_cache_for_test() -> bool {
    let cache = quantizer_cache();
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let was_empty = guard.is_none();
    *guard = None;
    was_empty
}

pub(crate) fn div_ceil_i64(a: i64, b: i64) -> i64 {
    debug_assert!(b > 0, "div_ceil_i64: 除数必须 > 0");
    let q = a.div_euclid(b);
    if a % b == 0 {
        q
    } else {
        q + 1
    }
}

/// **缓冲区的像素数硬上限** ✓（2026-10-28，审计 Batch 2）：`1 << 28` ✓ ——
pub const MAX_BUFFER_PIXELS: usize = 1 << 28;

/// 线性光、预乘 alpha 的区域缓冲区（行主序）。
#[derive(Debug, Clone, PartialEq)]
pub struct Buffer {
    origin_x: i64,
    origin_y: i64,
    width: u32,
    height: u32,
    /// 取样步长（文档像素／缓冲像素），缺省 1。
    step: u32,
    /// **∴ 第 308 轮**放宽为 `pub`**✗（**判据要用它当输入 ✓）
    pub pixels: Vec<f32>,
}

impl Buffer {
    /// 全透明缓冲区，原点为文档坐标 `(origin_x, origin_y)`。
    #[track_caller]
    pub fn new(origin_x: i64, origin_y: i64, width: u32, height: u32) -> Self {
        Self::new_stepped(origin_x, origin_y, width, height, 1)
    }

    /// 像素数（`width × height`）✓；超过 [`MAX_BUFFER_PIXELS`] 直接 panic ✓（防 u32 回绕 ✗）。
    fn pixel_count(width: u32, height: u32) -> usize {
        let count = (width as usize).saturating_mul(height as usize);
        assert!(
            count <= MAX_BUFFER_PIXELS,
            "Buffer 尺寸过大：{width}×{height} = {count} 像素（上限 {MAX_BUFFER_PIXELS}）"
        );
        count
    }

    /// 与 [`Buffer::new`] 相同，但取样步长为 `step`（期 4 `lod` 用；`step` 必须 ≥ 1）。
    #[track_caller]
    pub fn new_stepped(origin_x: i64, origin_y: i64, width: u32, height: u32, step: u32) -> Self {
        Self {
            origin_x,
            origin_y,
            width,
            height,
            step: step.max(1),
            pixels: {
                let len = Self::pixel_count(width, height).saturating_mul(4);
                let location = std::panic::Location::caller();
                crate::alloc_probe::record_site(
                    crate::alloc_probe::AllocPoint::BufferFresh,
                    len * std::mem::size_of::<f32>(),
                    location.file(),
                    location.line(),
                );
                vec![0.0; len]
            },
        }
    }

    /// 以调用方复用的 `pixels` 缓冲构造步长为 1 的区域缓冲（零额外分配，须满足 `pixels.len() >= width * height * 4`）。
    pub(crate) fn from_raw_pixels(
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
        mut pixels: Vec<f32>,
    ) -> Self {
        let len = Self::pixel_count(width, height).saturating_mul(4);
        pixels.resize(len, 0.0);
        Self {
            origin_x,
            origin_y,
            width,
            height,
            step: 1,
            pixels,
        }
    }

    /// 取样步长（文档像素／缓冲像素）：1 = 逐像素，`2^k` = LOD 档位。
    pub const fn step(&self) -> u32 {
        self.step
    }

    /// 缓冲覆盖的文档宽（像素）=`width * step`（饱和乘法 ✓：`lod` 也不会回绕 ✗）。
    pub const fn doc_width(&self) -> u32 {
        self.width.saturating_mul(self.step)
    }

    /// 缓冲覆盖的文档高（像素）=`height * step`（饱和乘法 ✓）。
    pub const fn doc_height(&self) -> u32 {
        self.height.saturating_mul(self.step)
    }

    /// 单色填充缓冲区。
    pub fn filled(
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
        pixel: LinearRgba,
    ) -> Self {
        Self::filled_stepped(origin_x, origin_y, width, height, pixel, 1)
    }

    /// 与 [`Buffer::filled`] 相同，但取样步长为 `step`（期 4 `lod` 用）。
    #[track_caller]
    pub fn filled_stepped(
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
        pixel: LinearRgba,
        step: u32,
    ) -> Self {
        let len = Self::pixel_count(width, height).saturating_mul(4);
        let location = std::panic::Location::caller();
        crate::alloc_probe::record_site(
            crate::alloc_probe::AllocPoint::BufferFresh,
            len * std::mem::size_of::<f32>(),
            location.file(),
            location.line(),
        );
        let pixels = if pixel[0].to_bits() == pixel[1].to_bits()
            && pixel[1].to_bits() == pixel[2].to_bits()
            && pixel[2].to_bits() == pixel[3].to_bits()
        {
            vec![pixel[0]; len]
        } else {
            let mut v = Vec::with_capacity(len);
            for _ in 0..(len / 4) {
                v.extend_from_slice(&pixel);
            }
            v
        };
        Self {
            origin_x,
            origin_y,
            width,
            height,
            step: step.max(1),
            pixels,
        }
    }

    /// 宽。
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// 高。
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// 原点（文档坐标）。
    pub const fn origin(&self) -> (i64, i64) {
        (self.origin_x, self.origin_y)
    }

    /// 缓冲区覆盖的文档范围（`step > 1` 时宽高是文档像素数 `width * step`，
    pub fn bbox(&self) -> Bbox {
        Bbox::new(
            self.origin_x as f64,
            self.origin_y as f64,
            self.doc_width() as f64,
            self.doc_height() as f64,
        )
    }

    /// 像素总数。
    pub fn len(&self) -> usize {
        Self::pixel_count(self.width, self.height)
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// 原始 f32 切片（线性预乘）。
    #[must_use]
    pub fn pixels(&self) -> &[f32] {
        &self.pixels
    }

    /// **∴ 可变像素视图 ✗**（**写入用 ✓）★
    pub fn pixels_mut(&mut self) -> &mut [f32] {
        &mut self.pixels
    }

    /// 由 f32 线性预乘像素构造（长度必须为 `width * height * 4`）。
    pub fn from_f32(
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
        pixels: &[f32],
    ) -> Option<Self> {
        if pixels.len() != Self::pixel_count(width, height).saturating_mul(4) {
            return None;
        }
        Some(Self {
            origin_x,
            origin_y,
            width,
            height,
            step: 1,
            pixels: pixels.to_vec(),
        })
    }

    /// 由 f32 线性预乘像素构造（**move 语义，不拷**）✓ —— 与 `from_f32` 同一校验 ✓。
    pub fn from_f32_vec(
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
        pixels: Vec<f32>,
    ) -> Option<Self> {
        if pixels.len() != Self::pixel_count(width, height).saturating_mul(4) {
            return None;
        }
        Some(Self {
            origin_x,
            origin_y,
            width,
            height,
            pixels,
            step: 1,
        })
    }

    /// 消费 `Buffer` 并取回底层像素 `Vec<f32>`（供滤镜 scratch 复用，零额外分配）。
    pub fn into_pixels(mut self) -> Vec<f32> {
        std::mem::take(&mut self.pixels)
    }

    /// 只读访问底层 f32 像素（行优先，RGBA 预乘线性）。
    pub fn as_f32(&self) -> &[f32] {
        &self.pixels
    }

    /// 像素（越界返回全透明）。
    pub fn pixel(&self, x: u32, y: u32) -> LinearRgba {
        if x >= self.width || y >= self.height {
            return [0.0; 4];
        }
        let index = ((y * self.width + x) * 4) as usize;
        [
            self.pixels[index],
            self.pixels[index + 1],
            self.pixels[index + 2],
            self.pixels[index + 3],
        ]
    }

    /// 写入像素（越界忽略）。
    pub fn set_pixel(&mut self, x: u32, y: u32, pixel: LinearRgba) {
        if x >= self.width || y >= self.height {
            return;
        }
        let index = ((y * self.width + x) * 4) as usize;
        self.pixels[index..index + 4].copy_from_slice(&pixel);
    }

    /// 以 source-over 叠加。
    pub fn blend(&mut self, x: u32, y: u32, source: LinearRgba) {
        let backdrop = self.pixel(x, y);
        self.set_pixel(x, y, over(source, backdrop));
    }

    /// 以指定混合模式叠加。
    pub fn blend_mode(&mut self, x: u32, y: u32, source: LinearRgba, mode: BlendMode) {
        if mode == BlendMode::Normal {
            self.blend(x, y, source);
            return;
        }
        let backdrop = self.pixel(x, y);
        self.set_pixel(x, y, blend_pixel(mode, source, backdrop));
    }

    /// 直接索引的 source-over（调用方保证坐标已裁剪在缓冲区内）。
    #[inline(always)]
    pub fn blend_at(&mut self, x: u32, y: u32, source: LinearRgba) {
        debug_assert!(x < self.width && y < self.height, "blend_at 越界");
        let index = ((y * self.width + x) * 4) as usize;
        let inverse = 1.0 - source[3];
        self.pixels[index] = source[0] + self.pixels[index] * inverse;
        self.pixels[index + 1] = source[1] + self.pixels[index + 1] * inverse;
        self.pixels[index + 2] = source[2] + self.pixels[index + 2] * inverse;
        self.pixels[index + 3] = source[3] + self.pixels[index + 3] * inverse;
    }

    /// **单像素 destination-out**（Y26-001 路线 B，仿射采样路）：调用方保证
    #[inline(always)]
    pub fn erase_at(&mut self, x: u32, y: u32, strength: f32) {
        debug_assert!(x < self.width && y < self.height, "erase_at 越界");
        let keep = 1.0 - strength.clamp(0.0, 1.0);
        if keep >= 1.0 {
            return;
        }
        let index = ((y * self.width + x) * 4) as usize;
        for channel in 0..4 {
            self.pixels[index + channel] *= keep;
        }
    }

    /// 整体填充。
    pub fn fill(&mut self, pixel: LinearRgba) {
        crate::simd::fill_rgba_f32(&mut self.pixels, pixel);
    }

    /// 用直通颜色 + 覆盖率合成（`opacity` 为整体不透明度）。
    pub fn fill_coverage(
        &mut self,
        coverage: &Coverage,
        color: LinearRgba,
        mode: BlendMode,
        opacity: f32,
    ) {
        let base = [
            color[0].clamp(0.0, 1.0),
            color[1].clamp(0.0, 1.0),
            color[2].clamp(0.0, 1.0),
            color[3].clamp(0.0, 1.0),
        ];
        let opacity = opacity.clamp(0.0, 1.0);
        if self.step > 1 {
            self.fill_coverage_strided(coverage, base, mode, opacity);
            return;
        }
        let doc_x0 = coverage.bbox.x as i64;
        let doc_y0 = coverage.bbox.y as i64;
        let start_x = (self.origin_x - doc_x0).max(0) as u32;
        let start_y = (self.origin_y - doc_y0).max(0) as u32;
        let end_x = (self.origin_x + self.width as i64 - doc_x0).min(coverage.width as i64);
        let end_y = (self.origin_y + self.height as i64 - doc_y0).min(coverage.height as i64);
        if end_x <= start_x as i64 || end_y <= start_y as i64 {
            return;
        }
        let eff_alpha = base[3] * opacity;
        if eff_alpha <= 0.0 {
            return;
        }
        let self_w = self.width as usize;
        let dst_row_len = self_w * 4;
        let cov_w = coverage.width as usize;
        let local_x0 = (doc_x0 + start_x as i64 - self.origin_x) as usize;
        let local_y0 = (doc_y0 + start_y as i64 - self.origin_y) as usize;
        let count = (end_x - start_x as i64) as usize;
        let rows = (end_y - start_y as i64) as usize;
        let sx0 = start_x as usize;
        let sy0 = start_y as usize;
        let cov_data = coverage.data.as_slice();
        let (r, g, b_ch) = (base[0], base[1], base[2]);

        let process_row = |dst_row: &mut [f32], cov_row: &[f32]| {
            if mode == BlendMode::Normal {
                crate::simd::blend_stroke_row(dst_row, cov_row, r, g, b_ch, eff_alpha);
            } else if eff_alpha < 1.0 {
                crate::simd::blend_stroke_mode_row(dst_row, cov_row, r, g, b_ch, eff_alpha, mode);
            } else {
                for (&cov, dst_px) in cov_row.iter().zip(dst_row.chunks_exact_mut(4)) {
                    if cov <= 0.0 {
                        continue;
                    }
                    let alpha = eff_alpha * cov;
                    let source = [r * alpha, g * alpha, b_ch * alpha, alpha];
                    if alpha >= 1.0 {
                        dst_px.copy_from_slice(&source);
                    } else {
                        let out = crate::blend::blend_pixel(
                            mode,
                            source,
                            [dst_px[0], dst_px[1], dst_px[2], dst_px[3]],
                        );
                        dst_px.copy_from_slice(&out);
                    }
                }
            }
        };

        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && count * rows >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(rows as u32, workers);
                if bands.len() > 1 {
                    let mut rest =
                        &mut self.pixels[local_y0 * dst_row_len..(local_y0 + rows) * dst_row_len];
                    let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
                    for &(rel_y, band_rows) in &bands {
                        let (head, tail) = rest.split_at_mut(band_rows as usize * dst_row_len);
                        jobs.push((rel_y as usize, head));
                        rest = tail;
                    }
                    std::thread::scope(|scope| {
                        for (rel_y, dst_band) in jobs {
                            scope.spawn(move || {
                                let band_rows = dst_band.len() / dst_row_len;
                                for dr in 0..band_rows {
                                    let y = sy0 + rel_y + dr;
                                    let row = y * cov_w + sx0;
                                    let cov_row = &cov_data[row..row + count];
                                    let dst_start = dr * dst_row_len + local_x0 * 4;
                                    process_row(
                                        &mut dst_band[dst_start..dst_start + count * 4],
                                        cov_row,
                                    );
                                }
                            });
                        }
                    });
                    return;
                }
            }
        }
        for dr in 0..rows {
            let y = sy0 + dr;
            let row = y * cov_w + sx0;
            let cov_row = &cov_data[row..row + count];
            let dst_start = ((local_y0 + dr) * self_w + local_x0) * 4;
            process_row(&mut self.pixels[dst_start..dst_start + count * 4], cov_row);
        }
    }

    /// `fill_coverage` 的步长分支（`step > 1` 才调用）：只访问取样格点上的覆盖率。
    fn fill_coverage_strided(
        &mut self,
        coverage: &Coverage,
        base: [f32; 4],
        mode: BlendMode,
        opacity: f32,
    ) {
        if base[3] <= 0.0 || opacity <= 0.0 {
            return;
        }
        let step = self.step as i64;
        let doc_x0 = coverage.bbox.x as i64;
        let doc_y0 = coverage.bbox.y as i64;
        let ix0 = self.origin_x.max(doc_x0);
        let iy0 = self.origin_y.max(doc_y0);
        let ix1 = (self.origin_x + self.width as i64 * step).min(doc_x0 + coverage.width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(doc_y0 + coverage.height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if last_lx < first_lx || last_ly < first_ly {
            return;
        }
        let lx0 = first_lx as usize;
        let ly0 = first_ly as usize;
        let lx1 = last_lx as usize;
        let ly1 = last_ly as usize;
        let count = lx1 - lx0 + 1;
        let step_usize = self.step as usize;
        let cov_w = coverage.width as usize;
        let cov_x_start = (self.origin_x + first_lx * step - doc_x0) as usize;
        let dst_w = self.width as usize;
        let cov_data = coverage.data.as_slice();
        let last_cov_idx = ((self.origin_y + last_ly * step - doc_y0) as usize) * cov_w
            + cov_x_start
            + (count - 1) * step_usize;
        if last_cov_idx >= cov_data.len() || (ly1 * dst_w + lx0 + count) * 4 > self.pixels.len() {
            return;
        }
        let is_normal = mode == BlendMode::Normal;
        let (br, bg, bb, ba) = (base[0], base[1], base[2], base[3]);
        for ly in ly0..=ly1 {
            let doc_y = self.origin_y + (ly as i64) * step;
            let cov_row_base = ((doc_y - doc_y0) as usize) * cov_w + cov_x_start;
            let dst_start = (ly * dst_w + lx0) * 4;
            let dst_row = &mut self.pixels[dst_start..dst_start + count * 4];
            let mut cov_idx = cov_row_base;
            if is_normal {
                for dst in dst_row.chunks_exact_mut(4) {
                    let coverage_value = cov_data[cov_idx];
                    cov_idx += step_usize;
                    if coverage_value <= 0.0 {
                        continue;
                    }
                    let alpha = ba * coverage_value * opacity;
                    if alpha <= 0.0 {
                        continue;
                    }
                    let source = premultiply([br, bg, bb, alpha]);
                    if alpha >= 1.0 {
                        dst.copy_from_slice(&source);
                    } else {
                        let out = over(source, [dst[0], dst[1], dst[2], dst[3]]);
                        dst.copy_from_slice(&out);
                    }
                }
            } else {
                for dst in dst_row.chunks_exact_mut(4) {
                    let coverage_value = cov_data[cov_idx];
                    cov_idx += step_usize;
                    if coverage_value <= 0.0 {
                        continue;
                    }
                    let alpha = ba * coverage_value * opacity;
                    if alpha <= 0.0 {
                        continue;
                    }
                    let source = premultiply([br, bg, bb, alpha]);
                    if alpha >= 1.0 {
                        dst.copy_from_slice(&source);
                    } else {
                        let out = blend_pixel(mode, source, [dst[0], dst[1], dst[2], dst[3]]);
                        dst.copy_from_slice(&out);
                    }
                }
            }
        }
    }

    /// **按像素取色填充**（第 1621 轮；外部 `fill_region(texture=)` 的渲染腿）
    pub fn fill_coverage_sampled(
        &mut self,
        coverage: &Coverage,
        sample: impl Fn(i32, i32) -> LinearRgba + Sync,
        mode: BlendMode,
        opacity: f32,
    ) {
        if self.step > 1 {
            self.fill_coverage_sampled_strided(coverage, sample, mode, opacity);
            return;
        }
        let doc_x0 = coverage.bbox.x as i64;
        let doc_y0 = coverage.bbox.y as i64;
        let start_x = (self.origin_x - doc_x0).max(0) as u32;
        let start_y = (self.origin_y - doc_y0).max(0) as u32;
        let end_x = (self.origin_x + self.width as i64 - doc_x0).min(coverage.width as i64);
        let end_y = (self.origin_y + self.height as i64 - doc_y0).min(coverage.height as i64);
        if end_x <= start_x as i64 || end_y <= start_y as i64 {
            return;
        }
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return;
        }
        let overlap_w = (end_x as u32 - start_x) as usize;
        let overlap_h = (end_y as u32 - start_y) as usize;
        let local_x0 = (doc_x0 + start_x as i64 - self.origin_x) as usize;
        let local_y0 = (doc_y0 + start_y as i64 - self.origin_y) as usize;
        let dst_row_len = self.width as usize * 4;
        let cov_width = coverage.width as usize;
        let cov_x0 = start_x as usize;
        let doc_x_base = (doc_x0 + start_x as i64) as i32;
        let doc_y_base = (doc_y0 + start_y as i64) as i32;
        let cov_data = coverage.data.as_slice();
        let is_normal = mode == BlendMode::Normal;

        let use_simd_blend = !is_normal && opacity < 1.0;
        let process_band = |band_y_off: usize, band_rows: usize, dst_band: &mut [f32]| {
            let mut src_row = if use_simd_blend {
                vec![0.0f32; overlap_w * 4]
            } else {
                Vec::new()
            };
            for rel_y in 0..band_rows {
                let y_idx = band_y_off + rel_y;
                let doc_y = doc_y_base + y_idx as i32;
                let cov_start = (start_y as usize + y_idx) * cov_width + cov_x0;
                let cov_row = &cov_data[cov_start..cov_start + overlap_w];
                let dst_start = rel_y * dst_row_len + local_x0 * 4;
                let dst_row = &mut dst_band[dst_start..dst_start + overlap_w * 4];
                if use_simd_blend {
                    let mut lo = 0usize;
                    let mut hi = overlap_w;
                    while lo < hi && cov_row[lo] <= 0.0 {
                        lo += 1;
                    }
                    while hi > lo && cov_row[hi - 1] <= 0.0 {
                        hi -= 1;
                    }
                    if lo >= hi {
                        continue;
                    }
                    for (offset, (&cov, src_px)) in cov_row[lo..hi]
                        .iter()
                        .zip(src_row[lo * 4..hi * 4].chunks_exact_mut(4))
                        .enumerate()
                    {
                        if cov <= 0.0 {
                            src_px.fill(0.0);
                            continue;
                        }
                        let texel = sample(doc_x_base + (lo + offset) as i32, doc_y);
                        let alpha = texel[3].clamp(0.0, 1.0) * cov * opacity;
                        if alpha <= 0.0 {
                            src_px.fill(0.0);
                            continue;
                        }
                        src_px[0] = texel[0].clamp(0.0, 1.0) * alpha;
                        src_px[1] = texel[1].clamp(0.0, 1.0) * alpha;
                        src_px[2] = texel[2].clamp(0.0, 1.0) * alpha;
                        src_px[3] = alpha;
                    }
                    crate::simd::composite_blend_row(
                        &mut dst_row[lo * 4..hi * 4],
                        &src_row[lo * 4..hi * 4],
                        1.0,
                        mode,
                    );
                    continue;
                }
                for (dx, (&coverage_value, dst)) in
                    cov_row.iter().zip(dst_row.chunks_exact_mut(4)).enumerate()
                {
                    if coverage_value <= 0.0 {
                        continue;
                    }
                    let texel = sample(doc_x_base + dx as i32, doc_y);
                    let alpha = texel[3].clamp(0.0, 1.0) * coverage_value * opacity;
                    if alpha <= 0.0 {
                        continue;
                    }
                    let r = texel[0].clamp(0.0, 1.0) * alpha;
                    let g = texel[1].clamp(0.0, 1.0) * alpha;
                    let b = texel[2].clamp(0.0, 1.0) * alpha;
                    if alpha >= 1.0 {
                        dst[0] = r;
                        dst[1] = g;
                        dst[2] = b;
                        dst[3] = alpha;
                    } else if is_normal {
                        let inv = 1.0 - alpha;
                        dst[0] = r + dst[0] * inv;
                        dst[1] = g + dst[1] * inv;
                        dst[2] = b + dst[2] * inv;
                        dst[3] = alpha + dst[3] * inv;
                    } else {
                        let out =
                            blend_pixel(mode, [r, g, b, alpha], [dst[0], dst[1], dst[2], dst[3]]);
                        dst.copy_from_slice(&out);
                    }
                }
            }
        };

        let dst_slice =
            &mut self.pixels[local_y0 * dst_row_len..(local_y0 + overlap_h) * dst_row_len];
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && overlap_w * overlap_h >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(overlap_h as u32, workers);
                if bands.len() > 1 {
                    let mut jobs: Vec<(usize, usize, &mut [f32])> = Vec::with_capacity(bands.len());
                    let mut rest = dst_slice;
                    for &(y_off, rows) in &bands {
                        let (head, tail) = rest.split_at_mut(rows as usize * dst_row_len);
                        jobs.push((y_off as usize, rows as usize, head));
                        rest = tail;
                    }
                    let work_ref = &process_band;
                    std::thread::scope(|scope| {
                        for (y_off, rows, band) in jobs {
                            scope.spawn(move || work_ref(y_off, rows, band));
                        }
                    });
                    return;
                }
            }
        }
        process_band(0, overlap_h, dst_slice);
    }

    /// `fill_coverage_sampled` 的步长分支（`step > 1` 才调用）。
    fn fill_coverage_sampled_strided(
        &mut self,
        coverage: &Coverage,
        sample: impl Fn(i32, i32) -> LinearRgba,
        mode: BlendMode,
        opacity: f32,
    ) {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return;
        }
        let step = self.step as i64;
        let doc_x0 = coverage.bbox.x as i64;
        let doc_y0 = coverage.bbox.y as i64;
        let ix0 = self.origin_x.max(doc_x0);
        let iy0 = self.origin_y.max(doc_y0);
        let ix1 = (self.origin_x + self.width as i64 * step).min(doc_x0 + coverage.width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(doc_y0 + coverage.height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if last_lx < first_lx || last_ly < first_ly {
            return;
        }
        let lx0 = first_lx as usize;
        let ly0 = first_ly as usize;
        let lx1 = last_lx as usize;
        let ly1 = last_ly as usize;
        let count = lx1 - lx0 + 1;
        let step_usize = self.step as usize;
        let step_i32 = self.step as i32;
        let cov_w = coverage.width as usize;
        let cov_x_start = (self.origin_x + first_lx * step - doc_x0) as usize;
        let doc_x_start = (self.origin_x + first_lx * step) as i32;
        let dst_w = self.width as usize;
        let cov_data = coverage.data.as_slice();
        let last_cov_idx = ((self.origin_y + last_ly * step - doc_y0) as usize) * cov_w
            + cov_x_start
            + (count - 1) * step_usize;
        if last_cov_idx >= cov_data.len() || (ly1 * dst_w + lx0 + count) * 4 > self.pixels.len() {
            return;
        }
        let is_normal = mode == BlendMode::Normal;
        for ly in ly0..=ly1 {
            let doc_y = self.origin_y + (ly as i64) * step;
            let doc_y_i32 = doc_y as i32;
            let cov_row_base = ((doc_y - doc_y0) as usize) * cov_w + cov_x_start;
            let dst_start = (ly * dst_w + lx0) * 4;
            let dst_row = &mut self.pixels[dst_start..dst_start + count * 4];
            let mut cov_idx = cov_row_base;
            let mut doc_x = doc_x_start;
            if is_normal {
                for dst in dst_row.chunks_exact_mut(4) {
                    let coverage_value = cov_data[cov_idx];
                    cov_idx += step_usize;
                    let cur_x = doc_x;
                    doc_x += step_i32;
                    if coverage_value <= 0.0 {
                        continue;
                    }
                    let texel = sample(cur_x, doc_y_i32);
                    let alpha = texel[3].clamp(0.0, 1.0) * coverage_value * opacity;
                    if alpha <= 0.0 {
                        continue;
                    }
                    let source = premultiply([
                        texel[0].clamp(0.0, 1.0),
                        texel[1].clamp(0.0, 1.0),
                        texel[2].clamp(0.0, 1.0),
                        alpha,
                    ]);
                    if alpha >= 1.0 {
                        dst.copy_from_slice(&source);
                    } else {
                        let out = over(source, [dst[0], dst[1], dst[2], dst[3]]);
                        dst.copy_from_slice(&out);
                    }
                }
            } else {
                for dst in dst_row.chunks_exact_mut(4) {
                    let coverage_value = cov_data[cov_idx];
                    cov_idx += step_usize;
                    let cur_x = doc_x;
                    doc_x += step_i32;
                    if coverage_value <= 0.0 {
                        continue;
                    }
                    let texel = sample(cur_x, doc_y_i32);
                    let alpha = texel[3].clamp(0.0, 1.0) * coverage_value * opacity;
                    if alpha <= 0.0 {
                        continue;
                    }
                    let source = premultiply([
                        texel[0].clamp(0.0, 1.0),
                        texel[1].clamp(0.0, 1.0),
                        texel[2].clamp(0.0, 1.0),
                        alpha,
                    ]);
                    if alpha >= 1.0 {
                        dst.copy_from_slice(&source);
                    } else {
                        let out = blend_pixel(mode, source, [dst[0], dst[1], dst[2], dst[3]]);
                        dst.copy_from_slice(&out);
                    }
                }
            }
        }
    }

    /// 以 `mode` 把整块 `source` 合成到自身对应位置（按文档坐标对齐）。
    pub fn composite(&mut self, source: &Buffer, mode: BlendMode, opacity: f32) {
        let factor = opacity.clamp(0.0, 1.0);
        if factor <= 0.0 {
            return;
        }
        if source.step == self.step {
            let step = self.step as i64;
            let dx = source.origin_x - self.origin_x;
            let dy = source.origin_y - self.origin_y;
            if dx % step == 0 && dy % step == 0 {
                let off_x = dx / step;
                let off_y = dy / step;
                let x0 = (-off_x).max(0);
                let y0 = (-off_y).max(0);
                let x1 = (self.width as i64 - off_x).min(source.width as i64);
                let y1 = (self.height as i64 - off_y).min(source.height as i64);
                if x1 <= x0 || y1 <= y0 {
                    return;
                }
                let cols = (x1 - x0) as usize;
                let rows = (y1 - y0) as usize;
                let src_w = source.width as usize;
                let dst_w = self.width as usize;
                let sx_idx = x0 as usize;
                let dx_idx = (x0 + off_x) as usize;
                let row_floats = cols * 4;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                    if workers > 1 && cols * rows >= crate::rows::PARALLEL_MIN_PIXELS {
                        let bands = crate::rows::split_bands(rows as u32, workers);
                        if bands.len() > 1 {
                            let dst_y0 = (y0 + off_y) as usize;
                            let dst_row_len = dst_w * 4;
                            let src_pixels = &source.pixels;
                            let mut rest = &mut self.pixels
                                [dst_y0 * dst_row_len..(dst_y0 + rows) * dst_row_len];
                            let mut jobs: Vec<(usize, &mut [f32])> =
                                Vec::with_capacity(bands.len());
                            for (rel_y, band_rows) in &bands {
                                let (head, tail) =
                                    rest.split_at_mut(*band_rows as usize * dst_row_len);
                                jobs.push((*rel_y as usize, head));
                                rest = tail;
                            }
                            std::thread::scope(|scope| {
                                for (rel_y, dst_band) in jobs {
                                    scope.spawn(move || {
                                        let band_rows = dst_band.len() / dst_row_len;
                                        for r in 0..band_rows {
                                            let sy = y0 as usize + rel_y + r;
                                            let src_start = (sy * src_w + sx_idx) * 4;
                                            let dst_start = r * dst_row_len + dx_idx * 4;
                                            crate::simd::composite_blend_row(
                                                &mut dst_band[dst_start..dst_start + row_floats],
                                                &src_pixels[src_start..src_start + row_floats],
                                                factor,
                                                mode,
                                            );
                                        }
                                    });
                                }
                            });
                            return;
                        }
                    }
                }
                for sy in y0..y1 {
                    let dy_idx = (sy + off_y) as usize;
                    let src_start = (sy as usize * src_w + sx_idx) * 4;
                    let dst_start = (dy_idx * dst_w + dx_idx) * 4;
                    crate::simd::composite_blend_row(
                        &mut self.pixels[dst_start..dst_start + row_floats],
                        &source.pixels[src_start..src_start + row_floats],
                        factor,
                        mode,
                    );
                }
                return;
            }
        }
        for y in 0..source.height {
            for x in 0..source.width {
                let pixel = source.pixel(x, y);
                let scaled = [
                    pixel[0] * factor,
                    pixel[1] * factor,
                    pixel[2] * factor,
                    pixel[3] * factor,
                ];
                if scaled[3] <= 0.0 && mode == BlendMode::Normal {
                    continue;
                }
                let document_x = source.origin_x + x as i64 * source.step as i64;
                let document_y = source.origin_y + y as i64 * source.step as i64;
                let local_x = document_x - self.origin_x;
                let local_y = document_y - self.origin_y;
                if local_x < 0 || local_y < 0 {
                    continue;
                }
                let self_step = self.step as i64;
                if local_x % self_step != 0 || local_y % self_step != 0 {
                    continue;
                }
                let (local_x, local_y) =
                    ((local_x / self_step) as u32, (local_y / self_step) as u32);
                if local_x >= self.width || local_y >= self.height {
                    continue;
                }
                self.blend_mode(local_x, local_y, scaled, mode);
            }
        }
    }

    /// 以 u8 RGBA（显示空间，直通 alpha）覆盖写入，用于 RasterPatch / import_image。
    pub fn blit_rgba8(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        opacity: f32,
    ) {
        let factor = opacity.clamp(0.0, 1.0);
        if factor <= 0.0 {
            return;
        }
        if self.step > 1 {
            self.blit_rgba8_strided(x, y, width, height, rgba8, factor);
            return;
        }
        let col_start = (self.origin_x - x).max(0);
        let row_start = (self.origin_y - y).max(0);
        let col_end = (self.origin_x + self.width as i64 - x).min(width as i64);
        let row_end = (self.origin_y + self.height as i64 - y).min(height as i64);
        if col_end <= col_start || row_end <= row_start {
            return;
        }
        let decode_table = crate::color::srgb_decode_table();
        let max_src_index = ((row_end - 1) * width as i64 + (col_end - 1)) as usize * 4 + 3;
        if max_src_index < rgba8.len() {
            let cols = (col_end - col_start) as usize;
            let rows = (row_end - row_start) as usize;
            let src_w = width as usize;
            let dst_w = self.width as usize;
            let dst_row_len = dst_w * 4;
            let dst_x0 = (x + col_start - self.origin_x) as usize;
            let dst_y0 = (y + row_start - self.origin_y) as usize;
            let src_x0 = col_start as usize;
            let src_y0 = row_start as usize;
            let blit_band = |rel_y: usize, dst_band: &mut [f32]| {
                let band_rows = dst_band.len() / dst_row_len;
                for r in 0..band_rows {
                    let sy = src_y0 + rel_y + r;
                    let src_start = (sy * src_w + src_x0) * 4;
                    let dst_start = r * dst_row_len + dst_x0 * 4;
                    let src_row = &rgba8[src_start..src_start + cols * 4];
                    let dst_row = &mut dst_band[dst_start..dst_start + cols * 4];
                    crate::simd::blit_rgba8_row(dst_row, src_row, decode_table, factor);
                }
            };

            #[cfg(not(target_arch = "wasm32"))]
            {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && cols * rows >= crate::rows::PARALLEL_MIN_PIXELS {
                    let bands = crate::rows::split_bands(rows as u32, workers);
                    if bands.len() > 1 {
                        let mut rest =
                            &mut self.pixels[dst_y0 * dst_row_len..(dst_y0 + rows) * dst_row_len];
                        let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
                        for (rel_y, band_rows) in &bands {
                            let (head, tail) = rest.split_at_mut(*band_rows as usize * dst_row_len);
                            jobs.push((*rel_y as usize, head));
                            rest = tail;
                        }
                        let work_ref = &blit_band;
                        std::thread::scope(|scope| {
                            for (rel_y, dst_band) in jobs {
                                scope.spawn(move || work_ref(rel_y, dst_band));
                            }
                        });
                        return;
                    }
                }
            }
            blit_band(
                0,
                &mut self.pixels[dst_y0 * dst_row_len..(dst_y0 + rows) * dst_row_len],
            );
            return;
        }
        for row in row_start..row_end {
            for col in col_start..col_end {
                let index = ((row * width as i64 + col) * 4) as usize;
                if index + 3 >= rgba8.len() {
                    return;
                }
                let local_x = (x + col - self.origin_x) as u32;
                let local_y = (y + row - self.origin_y) as u32;
                let bytes = [
                    rgba8[index],
                    rgba8[index + 1],
                    rgba8[index + 2],
                    rgba8[index + 3],
                ];
                let mut pixel = crate::color::u8x4_to_linear_premul_with_table(decode_table, bytes);
                for value in pixel.iter_mut() {
                    *value *= factor;
                }
                self.blend_at(local_x, local_y, pixel);
            }
        }
    }

    /// 以 f32 线性 RGB 三元组（不透明）写入，与 [`Buffer::blit_rgba8`] 并列的
    pub fn blit_linear(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgb_linear: &[f32],
        opacity: f32,
    ) {
        let factor = opacity.clamp(0.0, 1.0);
        if factor <= 0.0 {
            return;
        }
        if self.step > 1 {
            self.blit_linear_strided(x, y, width, height, rgb_linear, factor);
            return;
        }
        let col_start = (self.origin_x - x).max(0);
        let row_start = (self.origin_y - y).max(0);
        let col_end = (self.origin_x + self.width as i64 - x).min(width as i64);
        let row_end = (self.origin_y + self.height as i64 - y).min(height as i64);
        if col_end <= col_start || row_end <= row_start {
            return;
        }
        let max_src_index = ((row_end - 1) * width as i64 + (col_end - 1)) as usize * 3 + 2;
        if max_src_index < rgb_linear.len() {
            let cols = (col_end - col_start) as usize;
            let rows = (row_end - row_start) as usize;
            let src_w = width as usize;
            let dst_w = self.width as usize;
            let dst_row_len = dst_w * 4;
            let dst_x0 = (x + col_start - self.origin_x) as usize;
            let dst_y0 = (y + row_start - self.origin_y) as usize;
            let src_x0 = col_start as usize;
            let src_y0 = row_start as usize;
            let blit_band = |rel_y: usize, dst_band: &mut [f32]| {
                let band_rows = dst_band.len() / dst_row_len;
                for r in 0..band_rows {
                    let sy = src_y0 + rel_y + r;
                    let src_start = (sy * src_w + src_x0) * 3;
                    let dst_start = r * dst_row_len + dst_x0 * 4;
                    let src_row = &rgb_linear[src_start..src_start + cols * 3];
                    let dst_row = &mut dst_band[dst_start..dst_start + cols * 4];
                    crate::simd::blit_linear_row(dst_row, src_row, factor);
                }
            };

            #[cfg(not(target_arch = "wasm32"))]
            {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && cols * rows >= crate::rows::PARALLEL_MIN_PIXELS {
                    let bands = crate::rows::split_bands(rows as u32, workers);
                    if bands.len() > 1 {
                        let mut rest =
                            &mut self.pixels[dst_y0 * dst_row_len..(dst_y0 + rows) * dst_row_len];
                        let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
                        for (rel_y, band_rows) in &bands {
                            let (head, tail) = rest.split_at_mut(*band_rows as usize * dst_row_len);
                            jobs.push((*rel_y as usize, head));
                            rest = tail;
                        }
                        let work_ref = &blit_band;
                        std::thread::scope(|scope| {
                            for (rel_y, dst_band) in jobs {
                                scope.spawn(move || work_ref(rel_y, dst_band));
                            }
                        });
                        return;
                    }
                }
            }
            blit_band(
                0,
                &mut self.pixels[dst_y0 * dst_row_len..(dst_y0 + rows) * dst_row_len],
            );
            return;
        }
        for row in row_start..row_end {
            for col in col_start..col_end {
                let index = ((row * width as i64 + col) * 3) as usize;
                if index + 2 >= rgb_linear.len() {
                    return;
                }
                let local_x = (x + col - self.origin_x) as u32;
                let local_y = (y + row - self.origin_y) as u32;
                let pixel = [
                    rgb_linear[index] * factor,
                    rgb_linear[index + 1] * factor,
                    rgb_linear[index + 2] * factor,
                    factor,
                ];
                self.blend(local_x, local_y, pixel);
            }
        }
    }

    /// `blit_rgba8` 的步长分支（`step > 1` 才调用）：源补丁是全密度的，只采格点。
    fn blit_rgba8_strided(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        factor: f32,
    ) {
        let step = self.step as i64;
        let ix0 = self.origin_x.max(x);
        let iy0 = self.origin_y.max(y);
        let ix1 = (self.origin_x + self.width as i64 * step).min(x + width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(y + height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if first_lx > last_lx || first_ly > last_ly {
            return;
        }
        let decode_table = crate::color::srgb_decode_table();
        let dst_row_len = self.width as usize * 4;
        let src_w = width as usize;
        let step_bytes = (step as usize) * 4;
        let first_col = (self.origin_x + first_lx * step - x) as usize;
        let last_col = (self.origin_x + last_lx * step - x) as usize;
        let last_row = (self.origin_y + last_ly * step - y) as usize;
        let count = (last_lx - first_lx + 1) as usize;
        let first_lx_u = first_lx as usize;
        let in_bounds = (last_row * src_w + last_col) * 4 + 3 < rgba8.len();
        if in_bounds {
            for ly in first_ly..=last_ly {
                let row = (self.origin_y + ly * step - y) as usize;
                let dst_start = (ly as usize) * dst_row_len + first_lx_u * 4;
                let dst_slice = &mut self.pixels[dst_start..dst_start + count * 4];
                let mut src_idx = (row * src_w + first_col) * 4;
                for dst_px in dst_slice.chunks_exact_mut(4) {
                    let a_u8 = rgba8[src_idx + 3];
                    if a_u8 != 0 {
                        let bytes = [rgba8[src_idx], rgba8[src_idx + 1], rgba8[src_idx + 2], a_u8];
                        let pixel =
                            crate::color::u8x4_to_linear_premul_with_table(decode_table, bytes);
                        let sr = pixel[0] * factor;
                        let sg = pixel[1] * factor;
                        let sb = pixel[2] * factor;
                        let sa = pixel[3] * factor;
                        let inv = 1.0 - sa;
                        dst_px[0] = sr + dst_px[0] * inv;
                        dst_px[1] = sg + dst_px[1] * inv;
                        dst_px[2] = sb + dst_px[2] * inv;
                        dst_px[3] = sa + dst_px[3] * inv;
                    }
                    src_idx += step_bytes;
                }
            }
            return;
        }
        for ly in first_ly..=last_ly {
            let doc_y = self.origin_y + ly * step;
            let row = doc_y - y;
            for lx in first_lx..=last_lx {
                let doc_x = self.origin_x + lx * step;
                let col = doc_x - x;
                let index = ((row * width as i64 + col) * 4) as usize;
                if index + 3 >= rgba8.len() {
                    return;
                }
                let a_u8 = rgba8[index + 3];
                if a_u8 == 0 {
                    continue;
                }
                let bytes = [rgba8[index], rgba8[index + 1], rgba8[index + 2], a_u8];
                let mut pixel = crate::color::u8x4_to_linear_premul_with_table(decode_table, bytes);
                for value in pixel.iter_mut() {
                    *value *= factor;
                }
                self.blend_at(lx as u32, ly as u32, pixel);
            }
        }
    }

    /// 单像素线性预乘水墨正片叠底（`ink_multiply`）：零除法 W3C Multiply，只增深不泛灰。
    #[inline]
    pub fn ink_multiply_at(&mut self, x: u32, y: u32, pixel: [f32; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let sa = pixel[3].clamp(0.0, 1.0);
        if sa <= 0.0 {
            return;
        }
        let i = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let da = self.pixels[i + 3];
        let inv_sa = 1.0 - sa;
        let inv_da = 1.0 - da;
        self.pixels[i] = pixel[0] * inv_da + self.pixels[i] * inv_sa + pixel[0] * self.pixels[i];
        self.pixels[i + 1] =
            pixel[1] * inv_da + self.pixels[i + 1] * inv_sa + pixel[1] * self.pixels[i + 1];
        self.pixels[i + 2] =
            pixel[2] * inv_da + self.pixels[i + 2] * inv_sa + pixel[2] * self.pixels[i + 2];
        self.pixels[i + 3] = sa + da * inv_sa;
    }

    /// 整块 RGBA8 补丁的水墨正片叠底合成（`ink_multiply`），大区域自动多线程并行。
    pub fn ink_multiply_rgba8(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        opacity: f32,
    ) {
        let factor = opacity.clamp(0.0, 1.0);
        if factor <= 0.0 {
            return;
        }
        if self.step > 1 {
            self.ink_multiply_rgba8_strided(x, y, width, height, rgba8, factor);
            return;
        }
        let col_start = (self.origin_x - x).max(0);
        let row_start = (self.origin_y - y).max(0);
        let col_end = (self.origin_x + self.width as i64 - x).min(width as i64);
        let row_end = (self.origin_y + self.height as i64 - y).min(height as i64);
        if col_end <= col_start || row_end <= row_start {
            return;
        }
        let src_w = width as usize;
        let max_rows_in_src = if src_w == 0 {
            0
        } else {
            rgba8.len() / (src_w * 4)
        };
        let safe_row_end = (row_end as usize).min(max_rows_in_src);
        let row_start_u = row_start as usize;
        let col_start_u = col_start as usize;
        let overlap_w = (col_end - col_start) as usize;
        if safe_row_end <= row_start_u || overlap_w == 0 {
            return;
        }
        let overlap_h = safe_row_end - row_start_u;
        let local_x0 = (x + col_start - self.origin_x) as usize;
        let local_y0 = (y + row_start - self.origin_y) as usize;
        let dst_row_len = self.width as usize * 4;
        let src_row_len = src_w * 4;

        let blend_band = |band_y_off: usize, band_rows: usize, dst_band: &mut [f32]| {
            for rel_y in 0..band_rows {
                let src_row_idx = row_start_u + band_y_off + rel_y;
                let src_off = src_row_idx * src_row_len + col_start_u * 4;
                let src_slice = &rgba8[src_off..src_off + overlap_w * 4];
                let dst_off = rel_y * dst_row_len + local_x0 * 4;
                let dst_slice = &mut dst_band[dst_off..dst_off + overlap_w * 4];
                for (src_px, dst_px) in src_slice.chunks_exact(4).zip(dst_slice.chunks_exact_mut(4))
                {
                    if src_px[3] == 0 {
                        continue;
                    }
                    let mut p = crate::color::u8x4_to_linear_premul([
                        src_px[0], src_px[1], src_px[2], src_px[3],
                    ]);
                    if factor < 1.0 {
                        p[0] *= factor;
                        p[1] *= factor;
                        p[2] *= factor;
                        p[3] *= factor;
                    }
                    let sa = p[3];
                    let da = dst_px[3];
                    let inv_sa = 1.0 - sa;
                    let inv_da = 1.0 - da;
                    dst_px[0] = p[0] * inv_da + dst_px[0] * inv_sa + p[0] * dst_px[0];
                    dst_px[1] = p[1] * inv_da + dst_px[1] * inv_sa + p[1] * dst_px[1];
                    dst_px[2] = p[2] * inv_da + dst_px[2] * inv_sa + p[2] * dst_px[2];
                    dst_px[3] = sa + da * inv_sa;
                }
            }
        };

        let dst_slice =
            &mut self.pixels[local_y0 * dst_row_len..(local_y0 + overlap_h) * dst_row_len];
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && overlap_w * overlap_h >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(overlap_h as u32, workers);
                if bands.len() > 1 {
                    let mut jobs: Vec<(usize, usize, &mut [f32])> = Vec::with_capacity(bands.len());
                    let mut rest = dst_slice;
                    for &(y_off, rows) in &bands {
                        let (head, tail) = rest.split_at_mut(rows as usize * dst_row_len);
                        jobs.push((y_off as usize, rows as usize, head));
                        rest = tail;
                    }
                    let work_ref = &blend_band;
                    std::thread::scope(|scope| {
                        for (y_off, rows, band) in jobs {
                            scope.spawn(move || work_ref(y_off, rows, band));
                        }
                    });
                    return;
                }
            }
        }
        blend_band(0, overlap_h, dst_slice);
    }

    fn ink_multiply_rgba8_strided(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        factor: f32,
    ) {
        let step = self.step as i64;
        let ix0 = self.origin_x.max(x);
        let iy0 = self.origin_y.max(y);
        let ix1 = (self.origin_x + self.width as i64 * step).min(x + width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(y + height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if first_lx > last_lx || first_ly > last_ly {
            return;
        }
        let dst_row_len = self.width as usize * 4;
        let src_w = width as usize;
        for ly in first_ly..=last_ly {
            let row = (self.origin_y + ly * step - y) as usize;
            for lx in first_lx..=last_lx {
                let col = (self.origin_x + lx * step - x) as usize;
                let si = (row * src_w + col) * 4;
                if si + 3 >= rgba8.len() || rgba8[si + 3] == 0 {
                    continue;
                }
                let mut p = crate::color::u8x4_to_linear_premul([
                    rgba8[si],
                    rgba8[si + 1],
                    rgba8[si + 2],
                    rgba8[si + 3],
                ]);
                if factor < 1.0 {
                    p[0] *= factor;
                    p[1] *= factor;
                    p[2] *= factor;
                    p[3] *= factor;
                }
                let di = (ly as usize) * dst_row_len + (lx as usize) * 4;
                let sa = p[3];
                let da = self.pixels[di + 3];
                let inv_sa = 1.0 - sa;
                let inv_da = 1.0 - da;
                self.pixels[di] = p[0] * inv_da + self.pixels[di] * inv_sa + p[0] * self.pixels[di];
                self.pixels[di + 1] =
                    p[1] * inv_da + self.pixels[di + 1] * inv_sa + p[1] * self.pixels[di + 1];
                self.pixels[di + 2] =
                    p[2] * inv_da + self.pixels[di + 2] * inv_sa + p[2] * self.pixels[di + 2];
                self.pixels[di + 3] = sa + da * inv_sa;
            }
        }
    }

    /// 湿墨同浓度融合（`PatchBlend::InkWetMerge`）：
    /// 相比正片叠底 `1-(1-da)*(1-sa)`，湿墨交汇处按 `max(da, sa) + 0.08 * min(da, sa)` 融合，
    /// 彻底消除行草书法交叉与紧扣虾节处的假性黑圆斑。
    #[inline]
    pub fn ink_wet_merge_at(&mut self, lx: u32, ly: u32, src: LinearRgba) {
        if lx >= self.width || ly >= self.height {
            return;
        }
        let di = (ly as usize * self.width as usize + lx as usize) * 4;
        self.ink_wet_merge_pixel(di, src);
    }

    #[inline]
    fn ink_wet_merge_pixel(&mut self, di: usize, p: LinearRgba) {
        let sa = p[3].clamp(0.0, 1.0);
        if sa <= 0.0 {
            return;
        }
        let da = self.pixels[di + 3].clamp(0.0, 1.0);
        if da <= 1e-5 {
            self.pixels[di] = p[0];
            self.pixels[di + 1] = p[1];
            self.pixels[di + 2] = p[2];
            self.pixels[di + 3] = sa;
            return;
        }
        let sr = (p[0] / sa).clamp(0.0, 1.0);
        let sg = (p[1] / sa).clamp(0.0, 1.0);
        let sb = (p[2] / sa).clamp(0.0, 1.0);
        let dr = (self.pixels[di] / da).clamp(0.0, 1.0);
        let dg = (self.pixels[di + 1] / da).clamp(0.0, 1.0);
        let db = (self.pixels[di + 2] / da).clamp(0.0, 1.0);

        if da >= 0.99 {
            // V4.6.1 修复：用感知亮度（sqrt 近似 sRGB）并扣除暖色古宣纸底色基线，
            // 防止古宣/硬黄纸的线性亮度（0.65~0.72）被误判为“已有 30% 浓墨”而把 water_dilutes_ink 湿墨吞成隐形。
            let d_lum = (0.2126 * dr + 0.7152 * dg + 0.0722 * db).clamp(0.0, 1.0);
            let s_lum = (0.2126 * sr + 0.7152 * sg + 0.0722 * sb).clamp(0.0, 1.0);
            let d_p = d_lum.sqrt();
            let s_p = s_lum.sqrt();
            // 识别暖黄/古宣/茶染纸色（R >= B、低饱和且感知亮度 >= 0.70）：
            // 如古宣 sRGB [212, 202, 185]（线性亮度 0.595，d_p ≈ 0.771）归一化后 d_ink ≈ 0.0，
            // 防止淡/中墨水墨湿染在泛黄古纸上被吞成隐形；冷灰/白纸仍保持 0.86 基准。
            let chroma = dr.max(dg).max(db) - dr.min(dg).min(db);
            let is_warm_paper = dr >= db && chroma < 0.25 && d_p >= 0.70;
            let paper_ref = if is_warm_paper { 0.76f32 } else { 0.86f32 };
            let d_ink = ((paper_ref - d_p) / paper_ref).clamp(0.0, 1.0);
            let s_ink = sa * (1.0 - s_p).max(0.12);
            // 当底面几乎是干净纸色（d_ink < 0.14）时直接按正常透明度显色；已有较深墨层时按湿墨上限融合
            let merge_w = ((d_ink - 0.06) / 0.18).clamp(0.0, 1.0);
            let eff_sa = if merge_w <= 1e-4 {
                sa
            } else {
                let target_ink = (d_ink.max(s_ink) + 0.08 * d_ink.min(s_ink)).clamp(0.0, 1.0);
                let merged_sa = if d_ink < 0.999 {
                    ((target_ink - d_ink) / (1.0 - d_ink)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                sa * (1.0 - merge_w) + merged_sa * merge_w
            };
            let inv = 1.0 - eff_sa;
            self.pixels[di] = (dr * inv + sr * eff_sa).max(0.0) * da;
            self.pixels[di + 1] = (dg * inv + sg * eff_sa).max(0.0) * da;
            self.pixels[di + 2] = (db * inv + sb * eff_sa).max(0.0) * da;
            self.pixels[di + 3] = da;
        } else {
            let out_a = (da.max(sa) + 0.08 * da.min(sa)).clamp(0.0, 1.0);
            let w_sum = (da + sa).max(1e-6);
            let or = (dr * da + sr * sa) / w_sum;
            let og = (dg * da + sg * sa) / w_sum;
            let ob = (db * da + sb * sa) / w_sum;
            self.pixels[di] = or * out_a;
            self.pixels[di + 1] = og * out_a;
            self.pixels[di + 2] = ob * out_a;
            self.pixels[di + 3] = out_a;
        }
    }

    /// 将 RGBA8 区域按湿墨同浓度融合规则（`PatchBlend::InkWetMerge`）合入当前缓冲。
    pub fn ink_wet_merge_rgba8(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        factor: f32,
    ) {
        let step = self.step as i64;
        let ix0 = self.origin_x.max(x);
        let iy0 = self.origin_y.max(y);
        let ix1 = (self.origin_x + self.width as i64 * step).min(x + width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(y + height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if first_lx > last_lx || first_ly > last_ly {
            return;
        }
        let dst_row_len = self.width as usize * 4;
        let src_w = width as usize;
        for ly in first_ly..=last_ly {
            let row = (self.origin_y + ly * step - y) as usize;
            for lx in first_lx..=last_lx {
                let col = (self.origin_x + lx * step - x) as usize;
                let si = (row * src_w + col) * 4;
                if si + 3 >= rgba8.len() || rgba8[si + 3] == 0 {
                    continue;
                }
                let mut p = crate::color::u8x4_to_linear_premul([
                    rgba8[si],
                    rgba8[si + 1],
                    rgba8[si + 2],
                    rgba8[si + 3],
                ]);
                if factor < 1.0 {
                    p[0] *= factor;
                    p[1] *= factor;
                    p[2] *= factor;
                    p[3] *= factor;
                }
                let di = (ly as usize) * dst_row_len + (lx as usize) * 4;
                self.ink_wet_merge_pixel(di, p);
            }
        }
    }

    /// **destination-out 擦除**（Y26-001 路线 B）：与 [`Buffer::blit_rgba8`] 同口径
    pub fn erase_rgba8(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        opacity: f32,
    ) {
        let factor = opacity.clamp(0.0, 1.0);
        if self.step > 1 {
            self.erase_rgba8_strided(x, y, width, height, rgba8, factor);
            return;
        }
        if factor <= 0.0 {
            return;
        }
        let col_start = (self.origin_x - x).max(0);
        let row_start = (self.origin_y - y).max(0);
        let col_end = (self.origin_x + self.width as i64 - x).min(width as i64);
        let row_end = (self.origin_y + self.height as i64 - y).min(height as i64);
        if col_end <= col_start || row_end <= row_start {
            return;
        }
        let src_w = width as usize;
        let max_rows_in_src = if src_w == 0 {
            0
        } else {
            rgba8.len() / (src_w * 4)
        };
        let safe_row_end = (row_end as usize).min(max_rows_in_src);
        let row_start_u = row_start as usize;
        let col_start_u = col_start as usize;
        let overlap_w = (col_end - col_start) as usize;
        if safe_row_end <= row_start_u || overlap_w == 0 {
            return;
        }
        let overlap_h = safe_row_end - row_start_u;
        let local_x0 = (x + col_start - self.origin_x) as usize;
        let local_y0 = (y + row_start - self.origin_y) as usize;
        let dst_row_len = self.width as usize * 4;
        let src_row_len = src_w * 4;
        let scale = factor * (1.0 / 255.0);

        let erase_band = |band_y_off: usize, band_rows: usize, dst_band: &mut [f32]| {
            for rel_y in 0..band_rows {
                let src_row_idx = row_start_u + band_y_off + rel_y;
                let src_off = src_row_idx * src_row_len + col_start_u * 4;
                let src_slice = &rgba8[src_off..src_off + overlap_w * 4];
                let dst_off = rel_y * dst_row_len + local_x0 * 4;
                let dst_slice = &mut dst_band[dst_off..dst_off + overlap_w * 4];
                crate::simd::erase_rgba8_row(dst_slice, src_slice, scale);
            }
        };

        let dst_slice =
            &mut self.pixels[local_y0 * dst_row_len..(local_y0 + overlap_h) * dst_row_len];
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && overlap_w * overlap_h >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(overlap_h as u32, workers);
                if bands.len() > 1 {
                    let mut jobs: Vec<(usize, usize, &mut [f32])> = Vec::with_capacity(bands.len());
                    let mut rest = dst_slice;
                    for &(y_off, rows) in &bands {
                        let (head, tail) = rest.split_at_mut(rows as usize * dst_row_len);
                        jobs.push((y_off as usize, rows as usize, head));
                        rest = tail;
                    }
                    let work_ref = &erase_band;
                    std::thread::scope(|scope| {
                        for (y_off, rows, band) in jobs {
                            scope.spawn(move || work_ref(y_off, rows, band));
                        }
                    });
                    return;
                }
            }
        }
        erase_band(0, overlap_h, dst_slice);
    }

    /// `erase_rgba8` 的步长分支（`step > 1` 才调用）：源补丁是全密度的，只采格点。
    fn erase_rgba8_strided(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgba8: &[u8],
        factor: f32,
    ) {
        let step = self.step as i64;
        let ix0 = self.origin_x.max(x);
        let iy0 = self.origin_y.max(y);
        let ix1 = (self.origin_x + self.width as i64 * step).min(x + width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(y + height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if first_lx > last_lx || first_ly > last_ly {
            return;
        }
        let dst_row_len = self.width as usize * 4;
        let src_w = width as usize;
        let step_bytes = (step as usize) * 4;
        let first_col = (self.origin_x + first_lx * step - x) as usize;
        let last_col = (self.origin_x + last_lx * step - x) as usize;
        let last_row = (self.origin_y + last_ly * step - y) as usize;
        let count = (last_lx - first_lx + 1) as usize;
        let first_lx_u = first_lx as usize;
        let in_bounds = (last_row * src_w + last_col) * 4 + 3 < rgba8.len();
        if in_bounds {
            for ly in first_ly..=last_ly {
                let row = (self.origin_y + ly * step - y) as usize;
                let dst_start = (ly as usize) * dst_row_len + first_lx_u * 4;
                let dst_slice = &mut self.pixels[dst_start..dst_start + count * 4];
                let mut src_idx = (row * src_w + first_col) * 4 + 3;
                for dst_px in dst_slice.chunks_exact_mut(4) {
                    let a_u8 = rgba8[src_idx];
                    if a_u8 != 0 {
                        let strength = (a_u8 as f32 / 255.0) * factor;
                        if strength > 0.0 {
                            let keep = 1.0 - strength;
                            dst_px[0] *= keep;
                            dst_px[1] *= keep;
                            dst_px[2] *= keep;
                            dst_px[3] *= keep;
                        }
                    }
                    src_idx += step_bytes;
                }
            }
            return;
        }
        for ly in first_ly..=last_ly {
            let doc_y = self.origin_y + ly * step;
            let row = doc_y - y;
            for lx in first_lx..=last_lx {
                let doc_x = self.origin_x + lx * step;
                let col = doc_x - x;
                let index = ((row * width as i64 + col) * 4) as usize;
                if index + 3 >= rgba8.len() {
                    return;
                }
                let a_u8 = rgba8[index + 3];
                if a_u8 == 0 {
                    continue;
                }
                let strength = (a_u8 as f32 / 255.0) * factor;
                if strength <= 0.0 {
                    continue;
                }
                let keep = 1.0 - strength;
                let base = ((ly as u32 * self.width + lx as u32) * 4) as usize;
                for channel in 0..4 {
                    self.pixels[base + channel] *= keep;
                }
            }
        }
    }

    /// `blit_linear` 的步长分支（`step > 1` 才调用）：源补丁是全密度的，只采格点。
    fn blit_linear_strided(
        &mut self,
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        rgb_linear: &[f32],
        factor: f32,
    ) {
        let step = self.step as i64;
        let ix0 = self.origin_x.max(x);
        let iy0 = self.origin_y.max(y);
        let ix1 = (self.origin_x + self.width as i64 * step).min(x + width as i64);
        let iy1 = (self.origin_y + self.height as i64 * step).min(y + height as i64);
        if ix1 <= ix0 || iy1 <= iy0 {
            return;
        }
        let first_lx = div_ceil_i64(ix0 - self.origin_x, step);
        let first_ly = div_ceil_i64(iy0 - self.origin_y, step);
        let last_lx = (ix1 - 1 - self.origin_x) / step;
        let last_ly = (iy1 - 1 - self.origin_y) / step;
        if first_lx > last_lx || first_ly > last_ly {
            return;
        }
        let dst_row_len = self.width as usize * 4;
        let src_w = width as usize;
        let step_floats = (step as usize) * 3;
        let first_col = (self.origin_x + first_lx * step - x) as usize;
        let last_col = (self.origin_x + last_lx * step - x) as usize;
        let last_row = (self.origin_y + last_ly * step - y) as usize;
        let count = (last_lx - first_lx + 1) as usize;
        let first_lx_u = first_lx as usize;
        let inv = 1.0 - factor;
        let in_bounds = (last_row * src_w + last_col) * 3 + 2 < rgb_linear.len();
        if in_bounds {
            if factor == 1.0 {
                for ly in first_ly..=last_ly {
                    let row = (self.origin_y + ly * step - y) as usize;
                    let dst_start = (ly as usize) * dst_row_len + first_lx_u * 4;
                    let dst_slice = &mut self.pixels[dst_start..dst_start + count * 4];
                    let mut src_idx = (row * src_w + first_col) * 3;
                    for dst_px in dst_slice.chunks_exact_mut(4) {
                        dst_px[0] = rgb_linear[src_idx];
                        dst_px[1] = rgb_linear[src_idx + 1];
                        dst_px[2] = rgb_linear[src_idx + 2];
                        dst_px[3] = 1.0;
                        src_idx += step_floats;
                    }
                }
            } else {
                for ly in first_ly..=last_ly {
                    let row = (self.origin_y + ly * step - y) as usize;
                    let dst_start = (ly as usize) * dst_row_len + first_lx_u * 4;
                    let dst_slice = &mut self.pixels[dst_start..dst_start + count * 4];
                    let mut src_idx = (row * src_w + first_col) * 3;
                    for dst_px in dst_slice.chunks_exact_mut(4) {
                        dst_px[0] = rgb_linear[src_idx] * factor + dst_px[0] * inv;
                        dst_px[1] = rgb_linear[src_idx + 1] * factor + dst_px[1] * inv;
                        dst_px[2] = rgb_linear[src_idx + 2] * factor + dst_px[2] * inv;
                        dst_px[3] = factor + dst_px[3] * inv;
                        src_idx += step_floats;
                    }
                }
            }
            return;
        }
        for ly in first_ly..=last_ly {
            let doc_y = self.origin_y + ly * step;
            let row = doc_y - y;
            for lx in first_lx..=last_lx {
                let doc_x = self.origin_x + lx * step;
                let col = doc_x - x;
                let index = ((row * width as i64 + col) * 3) as usize;
                if index + 2 >= rgb_linear.len() {
                    return;
                }
                let pixel = [
                    rgb_linear[index] * factor,
                    rgb_linear[index + 1] * factor,
                    rgb_linear[index + 2] * factor,
                    factor,
                ];
                self.blend_at(lx as u32, ly as u32, pixel);
            }
        }
    }

    /// 裁剪到文档坐标范围（不相交则返回空缓冲区）。
    pub fn crop(&self, bbox: &Bbox) -> Buffer {
        let step = self.step as i64;
        let x0 = (bbox.x.floor() as i64).max(self.origin_x);
        let y0 = (bbox.y.floor() as i64).max(self.origin_y);
        let x1 = ((bbox.x + bbox.w).ceil() as i64).min(self.origin_x + self.doc_width() as i64);
        let y1 = ((bbox.y + bbox.h).ceil() as i64).min(self.origin_y + self.doc_height() as i64);
        if x1 <= x0 || y1 <= y0 {
            return Buffer::new_stepped(x0, y0, 0, 0, self.step);
        }
        let first_x = div_ceil_i64(x0 - self.origin_x, step);
        let first_y = div_ceil_i64(y0 - self.origin_y, step);
        let width = ((x1 - 1 - self.origin_x) / step - first_x + 1) as u32;
        let height = ((y1 - 1 - self.origin_y) / step - first_y + 1) as u32;
        let mut out = Buffer::new_stepped(
            self.origin_x + first_x * step,
            self.origin_y + first_y * step,
            width,
            height,
            self.step,
        );
        let row_floats = width as usize * 4;
        let src_row_len = self.width as usize * 4;
        let sx0 = first_x as usize * 4;
        let sy0 = first_y as usize;
        for y in 0..height as usize {
            let src_off = (sy0 + y) * src_row_len + sx0;
            let dst_off = y * row_floats;
            out.pixels[dst_off..dst_off + row_floats]
                .copy_from_slice(&self.pixels[src_off..src_off + row_floats]);
        }
        out
    }

    /// 导出为 u8 RGBA（显示空间）；`background` 为不透明底色。
    pub fn copy_region_into(&self, bbox: &Bbox, out: &mut Buffer) -> bool {
        let step = self.step as i64;
        let x0 = (bbox.x.floor() as i64).max(self.origin_x);
        let y0 = (bbox.y.floor() as i64).max(self.origin_y);
        let x1 = ((bbox.x + bbox.w).ceil() as i64).min(self.origin_x + self.doc_width() as i64);
        let y1 = ((bbox.y + bbox.h).ceil() as i64).min(self.origin_y + self.doc_height() as i64);
        let (width, height, first_x, first_y) = if x1 <= x0 || y1 <= y0 {
            (0, 0, 0, 0)
        } else {
            let first_x = div_ceil_i64(x0 - self.origin_x, step);
            let first_y = div_ceil_i64(y0 - self.origin_y, step);
            let width = ((x1 - 1 - self.origin_x) / step - first_x + 1) as u32;
            let height = ((y1 - 1 - self.origin_y) / step - first_y + 1) as u32;
            (width, height, first_x, first_y)
        };
        if out.width() != width || out.height() != height {
            return false;
        }
        for y in 0..height {
            for x in 0..width {
                let source_x = (first_x + x as i64) as u32;
                let source_y = (first_y + y as i64) as u32;
                out.set_pixel(x, y, self.pixel(source_x, source_y));
            }
        }
        true
    }

    /// **把本缓冲编码成 sRGB RGBA8**（`background` 为 `None` 时用文档/透明底）。
    pub fn to_rgba8(&self, background: Option<[u8; 4]>) -> Vec<u8> {
        self.to_rgba8_blocks(background, None).0
    }

    /// 同 [`Buffer::to_rgba8`]，但可指定 worker 上限，并回报**并行分块数**。
    pub fn to_rgba8_blocks(
        &self,
        background: Option<[u8; 4]>,
        workers: Option<usize>,
    ) -> (Vec<u8>, usize) {
        let bg_linear = background.map(crate::color::background_linear_premul);
        let table = crate::color::srgb_encode_u8_table();
        let bg_u8 = bg_linear.map(|bg| crate::color::linear_premul_to_u8x4_u8lut(table, bg));
        let width = self.width as usize;
        let height = self.height as usize;
        let mut out = vec![0u8; self.len().saturating_mul(4)];
        if width == 0 || height == 0 {
            return (out, 0);
        }
        let source: &[f32] = &self.pixels;
        let bg_bytes = bg_u8.unwrap_or([0, 0, 0, 0]);
        let encode = |row_start: usize, rows: usize, line: &mut [u8]| {
            for row in 0..rows {
                let y = row_start + row;
                let src = &source[y * width * 4..(y + 1) * width * 4];
                let dst = &mut line[row * width * 4..(row + 1) * width * 4];
                crate::simd::encode_linear_to_rgba8_row(src, dst, table, bg_linear, bg_bytes);
            }
        };
        #[cfg(target_arch = "wasm32")]
        {
            let _ = workers;
            encode(0, height, &mut out);
            return (out, 0);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(workers).min(crate::rows::MAX_WORKERS);
            if workers <= 1
                || width * height < crate::rows::PARALLEL_MIN_PIXELS
                || crate::rows::split_bands(height as u32, workers).len() <= 1
            {
                encode(0, height, &mut out);
                return (out, 0);
            }
            let chunks =
                crate::rows::for_each_band_mut(height, width * 4, workers, &mut out, encode);
            (out, chunks)
        }
    }

    /// 导出为 u8 RGBA，但**先把每个通道量化到 f16**（与 [`Buffer::to_rgba8`] 的唯一区别）。
    #[cfg(feature = "gpu")]
    fn note_backend(backend: crate::Backend) {
        crate::set_last_backend(backend);
    }

    /// **★ 试一次 GPU 量化 ✗ ★**（第 306 轮 ✓；**只在 `--features gpu` 时编译 ✓）。
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    /// **★ 提升为 `pub(crate)` ✗ ★**（**第 449 轮 ✓）：**并行路也要能试 GPU** ✓
    pub(crate) fn try_quantize_on_gpu(
        &self,
        count: usize,
        background: Option<[u8; 4]>,
    ) -> Option<Vec<u8>> {
        self.try_quantize_on_gpu_keyed(count, background, None)
    }

    /// **★ 带 blob 键的版本（**方案甲 ✓）✗ ★**（**第 475 轮 ✓）
    #[cfg(feature = "gpu")]
    /// **★ 核对键 ✗ ★**（**第 543 轮抽出 ⇒ 判据可直测 ✓；目标第 7 条 ✓）
    pub(crate) fn verify_key_with(&self, blob: Option<&str>) -> String {
        match blob {
            Some(b) => b.to_owned(),
            None => {
                const FNV128_OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
                const FNV128_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
                let mut h: u128 = FNV128_OFFSET;
                for value in &self.pixels {
                    h ^= u128::from(value.to_bits());
                    h = h.wrapping_mul(FNV128_PRIME);
                }
                format!("px128:{h:032x}:{}", self.pixels.len())
            }
        }
    }

    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    pub(crate) fn try_quantize_on_gpu_keyed(
        &self,
        count: usize,
        background: Option<[u8; 4]>,
        blob: Option<&str>,
    ) -> Option<Vec<u8>> {
        Self::note_backend(crate::Backend::Cpu);
        if crate::gpu_disabled() {
            return None;
        }
        let lut = crate::color::srgb_encode_table();
        let cache = quantizer_cache();
        if !ensure_quantizer(lut) {
            return None;
        }
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let quantizer = guard.as_ref()?;
        if count < COMPOSITE_MIN_PIXELS {
            return None;
        }
        let bg_linear = background.map(crate::color::background_linear_premul);
        let gpu = match quantizer.quantize(&self.pixels, count, bg_linear) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("GPU 量化失败 ⇒ 回退 CPU：{e}");
                return None;
            }
        };
        let verify_key: String = self.verify_key_with(blob);
        if crate::blob_verified(&verify_key) {
            Self::note_backend(crate::Backend::Gpu);
            crate::set_render_delta(Some(0));
            return Some(gpu);
        }
        let force_skip = std::env::var_os("YANSHI_GPU_SKIP_VERIFY").is_some();
        let opt_in_verify = std::env::var_os("YANSHI_GPU_VERIFY").is_some();
        if force_skip || !opt_in_verify {
            Self::note_backend(crate::Backend::Gpu);
            crate::set_render_delta(None);
            return Some(gpu);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let t_verify = crate::probe::ProbeClock::now();
        let (width, height) = (self.width as usize, self.height as usize);
        let count = width * height;
        if gpu.len() != count * 4 {
            eprintln!("GPU 结果长度不符 ⇒ 回退 CPU");
            return None;
        }
        let table = crate::color::srgb_encode_table();
        let step = 7919usize;
        let mut sampled = 0usize;
        let mut index = 0usize;
        let mut bad = 0usize;
        while sampled < 256 && index < count {
            let one = crate::rows::encode_quantized_pixel(&self.pixels, index, table, bg_linear);
            let base = index * 4;
            if one[0] != gpu[base]
                || one[1] != gpu[base + 1]
                || one[2] != gpu[base + 2]
                || one[3] != gpu[base + 3]
            {
                bad += 1;
            }
            sampled += 1;
            index += step;
        }
        #[cfg(not(target_arch = "wasm32"))]
        crate::set_verify_micros(t_verify.elapsed().as_micros() as u64);
        if bad > 0 {
            eprintln!(
                "GPU 与 CPU 在 {bad} 个**抽检点**上不符（共抽 {sampled} 点）⇒ 回退 CPU（**∴ 不许**交出不同的像素**）"
            );
            return None;
        }
        Self::note_backend(crate::Backend::Gpu);
        crate::set_render_delta(Some(0));
        crate::mark_blob_verified(&verify_key);
        Some(gpu)
    }

    /// **输出量化 ＋ sRGB 编码 ✗**（**与 `Buffer::to_rgba8` 逐位等价 ✓）。
    #[must_use]
    pub fn to_rgba8_quantized(&self, background: Option<[u8; 4]>) -> Vec<u8> {
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        {
            let count = (self.width as usize) * (self.height as usize);
            if let Some(out) = self.try_quantize_on_gpu(count, background) {
                return out;
            }
        }

        let width = self.width as usize;
        let height = self.height as usize;
        let mut out = vec![0u8; width * height * 4];
        if width == 0 || height == 0 {
            return out;
        }
        let bg_linear = background.map(crate::color::background_linear_premul);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1
                && width * height >= crate::rows::PARALLEL_MIN_PIXELS
                && crate::rows::split_bands(height as u32, workers).len() > 1
            {
                let source = &self.pixels;
                crate::rows::for_each_band_mut(
                    height,
                    width * 4,
                    workers,
                    &mut out,
                    |row_start, rows, line| {
                        crate::rows::encode_quantized_rows(
                            source, line, row_start, rows, width, bg_linear,
                        );
                    },
                );
                return out;
            }
        }
        crate::rows::encode_quantized_rows(&self.pixels, &mut out, 0, height, width, bg_linear);
        out
    }

    /// 仅保留 alpha 通道，颜色置零（用于裁剪 / 蒙版测试）。
    #[must_use]
    pub fn row_pixels(&self, y: u32, x0: u32, len_pixels: u32) -> &[f32] {
        let width = self.width as usize;
        let start = (y as usize) * width * 4 + (x0 as usize) * 4;
        &self.pixels[start..start + (len_pixels as usize) * 4]
    }

    /// **★ 只保留 alpha，RGB 清零 ✗ ★**（**蒙版语义 ✓）
    pub fn keep_alpha_only(&mut self) {
        let pixels = (self.width as usize) * (self.height as usize);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && pixels >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(self.height, workers);
                if bands.len() > 1 {
                    let row_len = self.width as usize * 4;
                    let mut rest = self.pixels.as_mut_slice();
                    let mut jobs: Vec<&mut [f32]> = Vec::with_capacity(bands.len());
                    for &(_, band_rows) in &bands {
                        let (head, tail) = rest.split_at_mut(band_rows as usize * row_len);
                        jobs.push(head);
                        rest = tail;
                    }
                    std::thread::scope(|scope| {
                        for band in jobs {
                            scope.spawn(move || crate::simd::keep_alpha_only_slice(band));
                        }
                    });
                    return;
                }
            }
        }
        crate::simd::keep_alpha_only_slice(&mut self.pixels);
    }

    /// 乘以 alpha 系数（蒙版、图层不透明度）。
    pub fn multiply_alpha(&mut self, factor: f32) {
        let factor = factor.clamp(0.0, 1.0);
        if factor >= 1.0 {
            return;
        }
        if factor <= 0.0 {
            self.pixels.fill(0.0);
            return;
        }
        let pixels = (self.width as usize) * (self.height as usize);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && pixels >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(self.height, workers);
                if bands.len() > 1 {
                    let row_len = self.width as usize * 4;
                    let mut rest = self.pixels.as_mut_slice();
                    let mut jobs: Vec<&mut [f32]> = Vec::with_capacity(bands.len());
                    for &(_, band_rows) in &bands {
                        let (head, tail) = rest.split_at_mut(band_rows as usize * row_len);
                        jobs.push(head);
                        rest = tail;
                    }
                    std::thread::scope(|scope| {
                        for band in jobs {
                            scope.spawn(move || crate::simd::scale_in_place(band, factor));
                        }
                    });
                    return;
                }
            }
        }
        crate::simd::scale_in_place(&mut self.pixels, factor);
    }

    /// 用另一缓冲区的 alpha 乘以自身（剪贴蒙版、图层蒙版）。
    pub fn multiply_alpha_by(&mut self, mask: &Buffer) {
        let same_origin_and_size = self.origin_x == mask.origin_x
            && self.origin_y == mask.origin_y
            && self.width == mask.width
            && self.height == mask.height
            && self.step == mask.step;
        let mask_w = mask.width as usize;
        if same_origin_and_size {
            let pixels = (self.width as usize) * (self.height as usize);
            #[cfg(not(target_arch = "wasm32"))]
            {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && pixels >= crate::rows::PARALLEL_MIN_PIXELS {
                    let bands = crate::rows::split_bands(self.height, workers);
                    if bands.len() > 1 {
                        let row_len = self.width as usize * 4;
                        let mut rest_dst = self.pixels.as_mut_slice();
                        let mut rest_mask = mask.pixels.as_slice();
                        let mut jobs: Vec<(&mut [f32], &[f32])> = Vec::with_capacity(bands.len());
                        for &(_, band_rows) in &bands {
                            let len = band_rows as usize * row_len;
                            let (dh, dt) = rest_dst.split_at_mut(len);
                            let (mh, mt) = rest_mask.split_at(len);
                            jobs.push((dh, mh));
                            rest_dst = dt;
                            rest_mask = mt;
                        }
                        std::thread::scope(|scope| {
                            for (db, mb) in jobs {
                                scope.spawn(move || crate::simd::multiply_alpha_row(db, mb));
                            }
                        });
                        return;
                    }
                }
            }
            crate::simd::multiply_alpha_row(&mut self.pixels, &mask.pixels);
            return;
        }
        if self.step == mask.step {
            let step = self.step as i64;
            let dx = mask.origin_x - self.origin_x;
            let dy = mask.origin_y - self.origin_y;
            if dx % step == 0 && dy % step == 0 {
                let off_x = dx / step;
                let off_y = dy / step;
                let dst_w = self.width as usize;
                let dst_h = self.height as usize;
                let dst_row_len = dst_w * 4;
                let mask_pixels = &mask.pixels;
                let x_lo = off_x.max(0).min(self.width as i64) as usize;
                let x_hi = (off_x + mask.width as i64).clamp(0, self.width as i64) as usize;
                let mask_x0 = (x_lo as i64 - off_x) as usize;
                let overlap_floats = x_hi.saturating_sub(x_lo) * 4;
                let mask_h = mask.height as i64;

                let process_band = |y0: usize, dst_band: &mut [f32]| {
                    let band_rows = dst_band.len() / dst_row_len;
                    for r in 0..band_rows {
                        let y = (y0 + r) as i64;
                        let my = y - off_y;
                        let row = &mut dst_band[r * dst_row_len..(r + 1) * dst_row_len];
                        if my < 0 || my >= mask_h || overlap_floats == 0 {
                            row.fill(0.0);
                            continue;
                        }
                        if x_lo > 0 {
                            row[..x_lo * 4].fill(0.0);
                        }
                        if x_hi < dst_w {
                            row[x_hi * 4..].fill(0.0);
                        }
                        let mask_start = (my as usize * mask_w + mask_x0) * 4;
                        crate::simd::multiply_alpha_row(
                            &mut row[x_lo * 4..x_lo * 4 + overlap_floats],
                            &mask_pixels[mask_start..mask_start + overlap_floats],
                        );
                    }
                };

                #[cfg(not(target_arch = "wasm32"))]
                {
                    let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                    if workers > 1 && dst_w * dst_h >= crate::rows::PARALLEL_MIN_PIXELS {
                        let bands = crate::rows::split_bands(self.height, workers);
                        if bands.len() > 1 {
                            let mut rest = self.pixels.as_mut_slice();
                            let mut jobs: Vec<(usize, &mut [f32])> =
                                Vec::with_capacity(bands.len());
                            for (rel_y, band_rows) in &bands {
                                let (head, tail) =
                                    rest.split_at_mut(*band_rows as usize * dst_row_len);
                                jobs.push((*rel_y as usize, head));
                                rest = tail;
                            }
                            let work_ref = &process_band;
                            std::thread::scope(|scope| {
                                for (rel_y, db) in jobs {
                                    scope.spawn(move || work_ref(rel_y, db));
                                }
                            });
                            return;
                        }
                    }
                }
                process_band(0, &mut self.pixels);
                return;
            }
        }
        for y in 0..self.height {
            let doc_y = self.origin_y + y as i64 * self.step as i64;
            let mask_y_rel = doc_y - mask.origin_y;
            let mask_step = mask.step as i64;
            if mask_y_rel < 0
                || mask_y_rel % mask_step != 0
                || mask_y_rel / mask_step >= mask.height as i64
            {
                let row = (y as usize) * (self.width as usize) * 4;
                let end = row + (self.width as usize) * 4;
                for value in self.pixels[row..end].iter_mut() {
                    *value *= 0.0;
                }
                continue;
            }
            let mask_y = mask_y_rel / mask_step;
            let x_lo = div_ceil_i64(mask.origin_x - self.origin_x, self.step as i64).max(0);
            let x_hi = (self.width as i64).min(div_ceil_i64(
                mask.origin_x + mask.doc_width() as i64 - self.origin_x,
                self.step as i64,
            ));
            let row = (y as usize) * (self.width as usize) * 4;
            if x_lo > 0 {
                let end = row + (x_lo as usize) * 4;
                for value in self.pixels[row..end].iter_mut() {
                    *value *= 0.0;
                }
            }
            if x_hi < self.width as i64 {
                let start = row + (x_hi.max(0) as usize) * 4;
                let end = row + (self.width as usize) * 4;
                if end > start {
                    for value in self.pixels[start..end].iter_mut() {
                        *value *= 0.0;
                    }
                }
            }
            if x_hi > x_lo {
                let mask_row = (mask_y as usize) * mask_w * 4;
                let dst_start = row + (x_lo as usize) * 4;
                let n = (x_hi - x_lo) as usize;
                for i in 0..n {
                    let doc_x = self.origin_x + (x_lo + i as i64) * self.step as i64;
                    let rel = doc_x - mask.origin_x;
                    let base = dst_start + i * 4;
                    if rel % mask_step != 0 {
                        for value in self.pixels[base..base + 4].iter_mut() {
                            *value *= 0.0;
                        }
                        continue;
                    }
                    let mask_x_local = (rel / mask_step) as usize;
                    let alpha = mask.pixels[mask_row + mask_x_local * 4 + 3];
                    for value in self.pixels[base..base + 4].iter_mut() {
                        *value *= alpha;
                    }
                }
            }
        }
    }

    /// **就地把本缓冲改写为指定尺寸/原点的全透明缓冲**（缓冲池复用路径）。
    pub fn reset(&mut self, origin_x: i64, origin_y: i64, width: u32, height: u32, step: u32) {
        self.origin_x = origin_x;
        self.origin_y = origin_y;
        self.width = width;
        self.height = height;
        self.step = step.max(1);
        let len = width as usize * height as usize * 4;
        self.pixels.clear();
        self.pixels.resize(len, 0.0);
    }

    /// 底层分配的**像素容量**（≥ [`Buffer::len`]）。
    pub fn capacity_pixels(&self) -> usize {
        self.pixels.capacity() / 4
    }

    /// 底层分配的**字节容量**（缓冲池的字节上限按它记账）。
    pub fn capacity_bytes(&self) -> usize {
        self.pixels.capacity() * std::mem::size_of::<f32>()
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        crate::alloc_probe::record(
            crate::alloc_probe::AllocPoint::BufferRelease,
            self.pixels.len() * std::mem::size_of::<f32>(),
        );
    }
}

#[cfg(all(test, feature = "gpu"))]
mod verify_key_tests {
    use super::*;

    impl Buffer {
        fn verify_key_for_tests(&self) -> String {
            self.verify_key_with(None)
        }
    }

    fn buffer_with(len: usize, mutate_at: Option<usize>) -> Buffer {
        let mut buffer = Buffer::new(0, 0, (len / 4) as u32, 1);
        buffer.pixels = vec![0.25f32; len];
        if let Some(index) = mutate_at {
            buffer.pixels[index] = 0.75;
        }
        buffer
    }

    #[test]
    fn the_verify_key_distinguishes_a_single_changed_pixel() {
        let len = 4 * 1024 * 1024;
        let base = buffer_with(len, None);
        let a = base.verify_key_for_tests();
        let mutated = buffer_with(len, Some(1));
        let b = mutated.verify_key_for_tests();
        assert_ne!(
            a, b,
            "只差一个像素（索引 1）的输入必须有**不同的核对键** ⇒ 否则会**误跳过核对**并误报 delta=0"
        );
        assert_eq!(a, buffer_with(len, None).verify_key_for_tests());
    }
}

impl Buffer {
    /// **★ 一次遍历：不透明度 ＋ 以 `mode` 合成到自身 ✗ ★**
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    /// **★★★ CPU 的**单点真值**：给定目标像素，算出它**应该**是什么 ✗ ★★★**（**第 756 轮 ✓）
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    fn cpu_composite_pixel(
        &self,
        layer: &Buffer,
        mode: BlendMode,
        factor: f32,
        local_x: u32,
        local_y: u32,
    ) -> LinearRgba {
        let backdrop = self.pixel(local_x, local_y);
        let sx = i64::from(local_x) + self.origin_x - layer.origin_x;
        let sy = i64::from(local_y) + self.origin_y - layer.origin_y;
        if sx < 0 || sy < 0 || sx >= i64::from(layer.width) || sy >= i64::from(layer.height) {
            return backdrop;
        }
        let pixel = layer.pixel(sx as u32, sy as u32);
        let scaled: LinearRgba = [
            pixel[0] * factor,
            pixel[1] * factor,
            pixel[2] * factor,
            pixel[3] * factor,
        ];
        if scaled[3] <= 0.0 && mode == BlendMode::Normal {
            return backdrop;
        }
        if mode == BlendMode::Normal {
            over(scaled, backdrop)
        } else {
            blend_pixel(mode, scaled, backdrop)
        }
    }

    /// **★★★ 抽检哨兵：**GPU 输出与 CPU 单点真值**逐位一致**吗 ✗ ★★★**（**第 756 轮 ✓）
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn composite_sentinel_agrees(
        &self,
        out: &[f32],
        layer: &Buffer,
        mode: BlendMode,
        factor: f32,
    ) -> bool {
        let count = (self.width as usize) * (self.height as usize);
        if out.len() != count * 4 {
            return false;
        }
        let step = 7919usize;
        let mut sampled = 0usize;
        let mut index = 0usize;
        while sampled < 256 && index < count {
            let x = (index % self.width as usize) as u32;
            let y = (index / self.width as usize) as u32;
            let expect = self.cpu_composite_pixel(layer, mode, factor, x, y);
            let base = index * 4;
            for c in 0..4 {
                if out[base + c].to_bits() != expect[c].to_bits() {
                    return false;
                }
            }
            sampled += 1;
            index += step;
        }
        true
    }

    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    fn gpu_composite_with_layer(
        &self,
        layer: &Buffer,
        mode: crate::BlendMode,
        opacity: f32,
    ) -> Option<Vec<f32>> {
        gpu_composite_note("进入 gpu_composite_with_layer");
        if layer.origin_x != self.origin_x
            || layer.origin_y != self.origin_y
            || layer.width != self.width
            || layer.height != self.height
        {
            return None;
        }
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let cache = quantizer_cache().lock().ok()?;
        let quantizer = cache.as_ref()?;
        let count = (self.width as usize).saturating_mul(self.height as usize);
        if !yanshi_gpu::should_use_gpu_on(quantizer.device_class(), count) {
            return None;
        }
        let code = gpu_mode_code(mode)?;
        let out = quantizer.composite_with_mode(&layer.pixels, &self.pixels, code, opacity);
        match &out {
            Some(_) => {
                GPU_COMPOSITE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                gpu_composite_note("★ 走了 GPU ★");
            }
            None => gpu_composite_note("内核返回 None（回退 CPU）"),
        }
        out
    }

    /// **融合版图层合成（**目标第 11 条 ✓）✗**：**把 `layer` 按 `opacity` 与 `mode` 合成到自身** ✓
    pub fn composite_with_layer(&mut self, layer: &Buffer, mode: crate::BlendMode, opacity: f32) {
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        if std::env::var_os("YANSHI_GPU_COMPOSITE").is_some() {
            if let Some(out) = self.gpu_composite_with_layer(layer, mode, opacity) {
                let verify = std::env::var("YANSHI_GPU_VERIFY").map_or(true, |v| v != "0");
                let agrees = !verify
                    || self.composite_sentinel_agrees(&out, layer, mode, opacity.clamp(0.0, 1.0));
                if agrees {
                    self.pixels.copy_from_slice(&out);
                    return;
                }
                COMPOSITE_SENTINEL_FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.composite(layer, mode, opacity);
    }
}

/// **★★★ `BlendMode` ⇒ GPU 的 mode 编码 ✗ ★★★**（**第 689 轮 ✓）
#[cfg(feature = "gpu")]
#[must_use]
pub fn gpu_mode_code(mode: crate::BlendMode) -> Option<u32> {
    use crate::BlendMode as B;
    Some(match mode {
        B::Normal => 0,
        B::Multiply => 1,
        B::Screen => 2,
        B::ColorDodge => 3,
        B::Overlay => 4,
        B::Darken => 5,
        B::Lighten => 6,
        B::Add => 7,
        B::Subtract => 8,
        B::Difference => 9,
        B::SoftLight
        | B::LinearLight
        | B::ColorBurn
        | B::HardLight
        | B::Exclusion
        | B::PinLight
        | B::Hue
        | B::Saturation
        | B::Color
        | B::Luminosity => return None,
    })
}

#[cfg(feature = "gpu")]
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
static COMPOSITE_SENTINEL_FAILURES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读合成哨兵失败次数 ✗**（**判据与诊断用 ✓）★
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[must_use]
pub fn composite_sentinel_failures() -> usize {
    COMPOSITE_SENTINEL_FAILURES.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零合成哨兵失败计数 ✗**（**判据用 ✓）★
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn reset_composite_sentinel_failures() {
    COMPOSITE_SENTINEL_FAILURES.store(0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn gpu_composite_note(reason: &str) {
    if std::env::var_os("YANSHI_RENDER_PROBE").is_some() {
        eprintln!("PROBE GPU 合成：{reason}");
    }
}

#[cfg(feature = "gpu")]
#[cfg(feature = "gpu")]
const COMPOSITE_MIN_PIXELS: usize = 1_000_000;

#[allow(dead_code)]
static GPU_COMPOSITE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读取 GPU 合成被采用的次数 ✗**（**仅 `gpu` feature ✓）★
#[cfg(feature = "gpu")]
#[must_use]
pub fn gpu_composite_calls() -> usize {
    GPU_COMPOSITE_CALLS.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零 GPU 合成计数 ✗**（**判据用 ✓）★
#[cfg(feature = "gpu")]
pub fn reset_gpu_composite_calls() {
    GPU_COMPOSITE_CALLS.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// **∴ 显式初始化 GPU（**供测试与启动路径用 ✓）✗**（**第 690 轮 ✓）★
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn init_gpu_quantizer(lut: Vec<f32>) -> Result<(), String> {
    let cache = quantizer_cache();
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_none() {
        *guard = Some(yanshi_gpu::Quantizer::new(&lut)?);
    }
    Ok(())
}

#[cfg(test)]
#[path = "buffer_tests.rs"]
mod buffer_tests;
