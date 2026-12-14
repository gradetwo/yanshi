//! Tile、Tile 网格与 Tile 缓存（设计文档 6.4 / 8.4 / 13.3 / 14.1）。

use crate::color::{u8x4_to_linear_premul_with_table, LinearRgba};
use crate::half::{f16_bits_to_f32, f32_to_f16_bits};
use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;

/// sRGB u8 → linear f16 位模式的静态查表（与 `f32_to_f16_bits(srgb_decode_table()[v])` 逐位一致）。
fn srgb_decode_f16_table() -> &'static [u16; 256] {
    static TABLE: OnceLock<[u16; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let decode = crate::color::srgb_decode_table();
        let mut out = [0u16; 256];
        for i in 0..256 {
            out[i] = f32_to_f16_bits(decode[i]);
        }
        out
    })
}
use yanshi_core::Bbox;

/// 默认 tile 边长（像素）。
pub const DEFAULT_TILE_SIZE: u32 = 256;
/// 允许的 tile 边长。
pub const ALLOWED_TILE_SIZES: [u32; 5] = [32, 64, 128, 256, 512];

/// Tile 在网格中的坐标。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct TileKey {
    /// 列。
    pub x: u32,
    /// 行。
    pub y: u32,
}

impl TileKey {
    /// 构造。
    pub const fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

/// 一个 tile：f16 线性预乘 RGBA 像素数组。
#[derive(Debug)]
pub struct Tile {
    key: TileKey,
    size: u32,
    pixels: Vec<u16>,
    /// 是否可能存在非透明像素（保守标志：写入即置 true，不会误报透明）。
    maybe_opaque: bool,
    /// 懒惰缓存的显示空间 sRGB RGBA8（按背景色键控；任意写入方法均清空）。
    rgba8_cache: OnceLock<(Option<[u8; 4]>, Vec<u8>)>,
}

impl Clone for Tile {
    fn clone(&self) -> Self {
        Self {
            key: self.key,
            size: self.size,
            pixels: self.pixels.clone(),
            maybe_opaque: self.maybe_opaque,
            rgba8_cache: OnceLock::new(),
        }
    }
}

impl Tile {
    /// 连同已预热的 `rgba8_cache` 一并克隆，供撤销/重做瓦片快照零重编码恢复。
    pub fn clone_with_rgba8_cache(&self) -> Self {
        let rgba8_cache = OnceLock::new();
        if let Some(cached) = self.rgba8_cache.get() {
            let _ = rgba8_cache.set(cached.clone());
        }
        Self {
            key: self.key,
            size: self.size,
            pixels: self.pixels.clone(),
            maybe_opaque: self.maybe_opaque,
            rgba8_cache,
        }
    }
}

impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.size == other.size
            && self.maybe_opaque == other.maybe_opaque
            && self.pixels == other.pixels
    }
}

impl Tile {
    /// 全透明 tile。
    pub fn new(key: TileKey, size: u32) -> Self {
        Self {
            key,
            size,
            pixels: vec![0u16; (size * size * 4) as usize],
            maybe_opaque: false,
            rgba8_cache: OnceLock::new(),
        }
    }

    /// 由 f32 线性预乘像素构造（长度必须是 `size*size*4`）。
    pub fn from_f32(key: TileKey, size: u32, data: &[f32]) -> Option<Self> {
        if data.len() != (size * size * 4) as usize {
            return None;
        }
        let pixels = crate::simd::f32_slice_to_f16_bits(data);
        let maybe_opaque = pixels.chunks_exact(4).any(|p| p[3] != 0);
        Some(Self {
            key,
            size,
            pixels,
            maybe_opaque,
            rgba8_cache: OnceLock::new(),
        })
    }

    /// 由 f32 线性预乘像素单遍构造 `Tile` 并直接预热 `rgba8_cache`（免去 f16→f32 二次解码）。
    pub fn from_f32_with_rgba8(
        key: TileKey,
        size: u32,
        data: &[f32],
        background: Option<[u8; 4]>,
    ) -> Option<Self> {
        let len = (size * size * 4) as usize;
        if data.len() != len {
            return None;
        }
        let pixels = crate::simd::f32_slice_to_f16_bits(data);
        let maybe_opaque = pixels.chunks_exact(4).any(|p| p[3] != 0);
        let table = crate::color::srgb_encode_u8_table();
        let bg_linear = background.map(crate::color::background_linear_premul);
        let bg_bytes = bg_linear
            .map(|bg| crate::color::linear_premul_to_u8x4_u8lut(table, bg))
            .unwrap_or([0, 0, 0, 0]);
        let mut rgba8 = vec![0u8; len];
        if !maybe_opaque {
            if bg_bytes != [0, 0, 0, 0] {
                for dst_pixel in rgba8.chunks_exact_mut(4) {
                    dst_pixel.copy_from_slice(&bg_bytes);
                }
            }
        } else {
            crate::simd::encode_quantized_row_simd(data, &mut rgba8, table, bg_linear, bg_bytes);
        }
        let rgba8_cache = OnceLock::new();
        let _ = rgba8_cache.set((background, rgba8));
        Some(Self {
            key,
            size,
            pixels,
            maybe_opaque,
            rgba8_cache,
        })
    }

    /// tile 坐标。
    pub const fn key(&self) -> TileKey {
        self.key
    }

    /// tile 边长。
    pub const fn size(&self) -> u32 {
        self.size
    }

    /// 是否全透明（渲染占位判断与空 tile 优化）。
    pub fn is_transparent(&self) -> bool {
        !self.maybe_opaque
    }

    /// 读取像素（越界返回全透明）。
    pub fn get(&self, x: u32, y: u32) -> LinearRgba {
        if x >= self.size || y >= self.size {
            return [0.0; 4];
        }
        let base = ((y * self.size + x) * 4) as usize;
        [
            f16_bits_to_f32(self.pixels[base]),
            f16_bits_to_f32(self.pixels[base + 1]),
            f16_bits_to_f32(self.pixels[base + 2]),
            f16_bits_to_f32(self.pixels[base + 3]),
        ]
    }

    /// 写入像素（越界忽略；写入即量化到 f16）。
    pub fn set(&mut self, x: u32, y: u32, pixel: LinearRgba) {
        if x >= self.size || y >= self.size {
            return;
        }
        self.rgba8_cache.take();
        if pixel[3] > 0.0 {
            self.maybe_opaque = true;
        }
        let base = ((y * self.size + x) * 4) as usize;
        for (offset, bits) in self.pixels[base..base + 4].iter_mut().zip(pixel) {
            *offset = f32_to_f16_bits(bits);
        }
    }

    /// **★★★ 逐行批量写入（**无边界检查 ⇒ 批量转换 ✓）✗ ★★★**（**第 632 轮 ✓）
    pub fn write_row_f32(&mut self, y: u32, x0: u32, src: &[f32]) {
        debug_assert!(y < self.size, "write_row_f32: y 越界");
        debug_assert!(
            x0 + (src.len() / 4) as u32 <= self.size,
            "write_row_f32: 行越界"
        );
        debug_assert_eq!(src.len() % 4, 0, "write_row_f32: 长度必须是 4 的倍数");
        self.rgba8_cache.take();
        let base = ((y * self.size + x0) * 4) as usize;
        crate::simd::f32_slice_to_f16_bits_into(src, &mut self.pixels[base..base + src.len()]);
        if !self.maybe_opaque && src.chunks_exact(4).any(|p| p[3] != 0.0) {
            self.maybe_opaque = true;
        }
    }

    /// 读取 tile 内 `(rx, ry, rw, rh)` 子矩形的线性预乘 `f32` 像素到 `dst`（行主序，长度至少 `rw * rh * 4`）。
    pub fn read_rect_f32(&self, rx: u32, ry: u32, rw: u32, rh: u32, dst: &mut [f32]) {
        debug_assert!(rx + rw <= self.size, "read_rect_f32: x 越界");
        debug_assert!(ry + rh <= self.size, "read_rect_f32: y 越界");
        let needed = (rw as usize) * (rh as usize) * 4;
        debug_assert!(dst.len() >= needed, "read_rect_f32: dst 缓冲不足");
        if rw == 0 || rh == 0 {
            return;
        }
        if !self.maybe_opaque {
            dst[..needed].fill(0.0);
            return;
        }
        let tile_stride = (self.size as usize) * 4;
        let dst_stride = (rw as usize) * 4;
        let rx_off = (rx as usize) * 4;
        for row in 0..rh as usize {
            let src_base = (ry as usize + row) * tile_stride + rx_off;
            let dst_base = row * dst_stride;
            let src_slice = &self.pixels[src_base..src_base + dst_stride];
            let dst_slice = &mut dst[dst_base..dst_base + dst_stride];
            for (d, &bits) in dst_slice.iter_mut().zip(src_slice.iter()) {
                *d = f16_bits_to_f32(bits);
            }
        }
    }

    /// 把 `src` 中 `(src_x0, src_y0, rw, rh)`（行步长 `src_stride_pixels` 像素）的线性预乘 `f32` 像素
    /// 回写到 tile 的 `(rx, ry, rw, rh)`，并**就地增量更新**已初始化的 `rgba8_cache`（零整块重编码、与 `to_rgba8` 逐字节一致）。
    #[allow(clippy::too_many_arguments)]
    pub fn patch_rect_from_strided_f32(
        &mut self,
        rx: u32,
        ry: u32,
        rw: u32,
        rh: u32,
        src: &[f32],
        src_stride_pixels: u32,
        src_x0: u32,
        src_y0: u32,
    ) {
        debug_assert!(rx + rw <= self.size, "patch_rect_from_strided_f32: x 越界");
        debug_assert!(ry + rh <= self.size, "patch_rect_from_strided_f32: y 越界");
        debug_assert!(
            src_x0 + rw <= src_stride_pixels,
            "patch_rect_from_strided_f32: src x 越界"
        );
        if rw == 0 || rh == 0 {
            return;
        }
        let tile_stride = (self.size as usize) * 4;
        let src_stride = (src_stride_pixels as usize) * 4;
        let row_len = (rw as usize) * 4;
        let rx_off = (rx as usize) * 4;
        let sx_off = (src_x0 as usize) * 4;

        for row in 0..rh as usize {
            let tile_base = (ry as usize + row) * tile_stride + rx_off;
            let src_base = (src_y0 as usize + row) * src_stride + sx_off;
            let src_row = &src[src_base..src_base + row_len];
            crate::simd::f32_slice_to_f16_bits_into(
                src_row,
                &mut self.pixels[tile_base..tile_base + row_len],
            );
            if !self.maybe_opaque && src_row.chunks_exact(4).any(|p| p[3] != 0.0) {
                self.maybe_opaque = true;
            }
        }

        if let Some((cached_bg, bytes)) = self.rgba8_cache.get_mut() {
            let table = crate::color::srgb_encode_u8_table();
            let bg_linear = cached_bg.map(crate::color::background_linear_premul);
            let bg_bytes = bg_linear
                .map(|bg| crate::color::linear_premul_to_u8x4_u8lut(table, bg))
                .unwrap_or([0, 0, 0, 0]);
            for row in 0..rh as usize {
                let base = (ry as usize + row) * tile_stride + rx_off;
                crate::simd::encode_f16_to_rgba8_row(
                    &self.pixels[base..base + row_len],
                    &mut bytes[base..base + row_len],
                    table,
                    bg_linear,
                    bg_bytes,
                );
            }
        }
    }

    /// 把紧密行主序的 `rw × rh` 线性预乘 `f32` 子矩形回写到 tile 的 `(rx, ry, rw, rh)` 并就地更新 `rgba8_cache`。
    pub fn patch_rect_f32(&mut self, rx: u32, ry: u32, rw: u32, rh: u32, src: &[f32]) {
        self.patch_rect_from_strided_f32(rx, ry, rw, rh, src, rw, 0, 0);
    }

    /// 把整块瓦片的线性预乘 `f32` 像素回写到 tile，并以新的 `bg` 就地刷新 `rgba8_cache`（避免背景色变更后重复编码）。
    pub fn patch_full_f32_with_bg(&mut self, src: &[f32], bg: Option<[u8; 4]>) {
        let total = (self.size as usize) * (self.size as usize) * 4;
        debug_assert_eq!(src.len(), total, "patch_full_f32_with_bg: 长度不匹配");
        crate::simd::f32_slice_to_f16_bits_into(src, &mut self.pixels);
        self.maybe_opaque = src.chunks_exact(4).any(|p| p[3] != 0.0);
        if let Some((cached_bg, bytes)) = self.rgba8_cache.get_mut() {
            *cached_bg = bg;
            let table = crate::color::srgb_encode_u8_table();
            let bg_linear = bg.map(crate::color::background_linear_premul);
            let bg_bytes = bg_linear
                .map(|c| crate::color::linear_premul_to_u8x4_u8lut(table, c))
                .unwrap_or([0, 0, 0, 0]);
            crate::simd::encode_f16_to_rgba8_row(&self.pixels, bytes, table, bg_linear, bg_bytes);
        }
    }

    /// 以 source-over 叠加像素。
    pub fn blend_over(&mut self, x: u32, y: u32, source: LinearRgba) {
        if source[3] > 0.0 {
            self.maybe_opaque = true;
        }
        let backdrop = self.get(x, y);
        self.set(x, y, crate::blend::over(source, backdrop));
    }

    /// 填充整块 tile。
    pub fn fill(&mut self, pixel: LinearRgba) {
        self.rgba8_cache.take();
        let bits = [
            f32_to_f16_bits(pixel[0]),
            f32_to_f16_bits(pixel[1]),
            f32_to_f16_bits(pixel[2]),
            f32_to_f16_bits(pixel[3]),
        ];
        for chunk in self.pixels.chunks_exact_mut(4) {
            chunk.copy_from_slice(&bits);
        }
        self.maybe_opaque = pixel[3] > 0.0;
    }

    /// 导出为 f32 线性预乘像素。
    pub fn to_f32(&self) -> Vec<f32> {
        self.pixels
            .iter()
            .map(|bits| f16_bits_to_f32(*bits))
            .collect()
    }

    /// 导出为 u8 RGBA（显示空间）；`background` 为不透明底色。
    pub fn to_rgba8(&self, background: Option<[u8; 4]>) -> Vec<u8> {
        let width = self.size as usize;
        let mut out = Vec::with_capacity(width * width * 4);
        self.to_rgba8_into(background, &mut out);
        out
    }

    /// 借用按背景色懒缓存的显示空间 u8 RGBA 切片（首次访问通过 F16C/SIMD 编码一次，
    /// 后续命中同一背景色时 O(1) 零量化返回；若已缓存其他背景色则返回 `None` 由调用方回退）。
    pub fn get_or_init_rgba8(&self, background: Option<[u8; 4]>) -> Option<&[u8]> {
        let (cached_bg, bytes) = self.rgba8_cache.get_or_init(|| {
            let mut out = Vec::new();
            self.to_rgba8_into(background, &mut out);
            (background, out)
        });
        if *cached_bg == background {
            Some(bytes.as_slice())
        } else {
            None
        }
    }

    /// 导出为 u8 RGBA 并写入可复用的 `out` 缓冲（避免多瓦片合成时逐块分配临时缓冲）。
    pub fn to_rgba8_into(&self, background: Option<[u8; 4]>, out: &mut Vec<u8>) {
        let width = self.size as usize;
        out.resize(width * width * 4, 0);
        let table = crate::color::srgb_encode_u8_table();
        let bg_linear = background.map(crate::color::background_linear_premul);
        let bg_bytes = bg_linear
            .map(|bg| crate::color::linear_premul_to_u8x4_u8lut(table, bg))
            .unwrap_or([0, 0, 0, 0]);
        if !self.maybe_opaque {
            if bg_bytes == [0, 0, 0, 0] {
                out.fill(0);
            } else {
                for dst_pixel in out.chunks_exact_mut(4) {
                    dst_pixel.copy_from_slice(&bg_bytes);
                }
            }
            return;
        }
        crate::simd::encode_f16_to_rgba8_row(&self.pixels, out, table, bg_linear, bg_bytes);
    }

    /// 该 tile 的字节数（f16 RGBA）。
    pub fn byte_len(&self) -> usize {
        self.pixels.len() * 2
    }

    /// 用 u8 RGBA（显示空间，直通 alpha）覆盖写入，用于 RasterPatch / import_image。
    pub fn blit_rgba8(&mut self, x0: i64, y0: i64, width: u32, height: u32, rgba8: &[u8]) {
        let decode_table = crate::color::srgb_decode_table();
        let decode_f16 = srgb_decode_f16_table();
        let max_src_pixels = rgba8.len() / 4;
        if max_src_pixels == 0 {
            return;
        }
        self.rgba8_cache.take();
        let src_w = width as i64;
        let tile_s = self.size as i64;
        let tile_initially_empty = !self.maybe_opaque;
        const ONE_F16: u16 = 0x3c00;

        for row in 0..height {
            let row_start_pixel = (row * width) as usize;
            if row_start_pixel >= max_src_pixels {
                return;
            }
            let max_cols_in_row = (max_src_pixels - row_start_pixel).min(width as usize);

            let y = y0 + row as i64;
            if y < 0 || y >= tile_s {
                continue;
            }

            let col_start = if x0 < 0 {
                x0.saturating_neg().min(src_w) as u32
            } else {
                0
            };
            let col_end = if x0 + src_w > tile_s {
                (tile_s - x0).max(0).min(src_w) as u32
            } else {
                width
            };
            let draw_col_end = col_end.min(max_cols_in_row as u32);
            if col_start >= draw_col_end {
                continue;
            }

            let tile_y = y as u32;
            let dst_x0 = (x0 + i64::from(col_start)) as u32;
            let count = (draw_col_end - col_start) as usize;
            let src_start = (row_start_pixel + col_start as usize) * 4;
            let dst_start = ((tile_y * self.size + dst_x0) * 4) as usize;
            let src_row = &rgba8[src_start..src_start + count * 4];
            let dst_row = &mut self.pixels[dst_start..dst_start + count * 4];

            let mut wrote_opaque = false;
            if tile_initially_empty {
                for (src_px, dst_px) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    let a = src_px[3];
                    if a == 0 {
                        continue;
                    }
                    wrote_opaque = true;
                    if a == 255 {
                        dst_px[0] = decode_f16[src_px[0] as usize];
                        dst_px[1] = decode_f16[src_px[1] as usize];
                        dst_px[2] = decode_f16[src_px[2] as usize];
                        dst_px[3] = ONE_F16;
                    } else {
                        let source = u8x4_to_linear_premul_with_table(
                            decode_table,
                            [src_px[0], src_px[1], src_px[2], a],
                        );
                        dst_px[0] = f32_to_f16_bits(source[0]);
                        dst_px[1] = f32_to_f16_bits(source[1]);
                        dst_px[2] = f32_to_f16_bits(source[2]);
                        dst_px[3] = f32_to_f16_bits(source[3]);
                    }
                }
            } else {
                for (src_px, dst_px) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    let a = src_px[3];
                    if a == 0 {
                        continue;
                    }
                    wrote_opaque = true;
                    if a == 255 {
                        dst_px[0] = decode_f16[src_px[0] as usize];
                        dst_px[1] = decode_f16[src_px[1] as usize];
                        dst_px[2] = decode_f16[src_px[2] as usize];
                        dst_px[3] = ONE_F16;
                        continue;
                    }
                    let source = u8x4_to_linear_premul_with_table(
                        decode_table,
                        [src_px[0], src_px[1], src_px[2], a],
                    );
                    if dst_px == [0, 0, 0, 0] {
                        dst_px[0] = f32_to_f16_bits(source[0]);
                        dst_px[1] = f32_to_f16_bits(source[1]);
                        dst_px[2] = f32_to_f16_bits(source[2]);
                        dst_px[3] = f32_to_f16_bits(source[3]);
                    } else {
                        let backdrop = [
                            f16_bits_to_f32(dst_px[0]),
                            f16_bits_to_f32(dst_px[1]),
                            f16_bits_to_f32(dst_px[2]),
                            f16_bits_to_f32(dst_px[3]),
                        ];
                        let result = crate::blend::over(source, backdrop);
                        dst_px[0] = f32_to_f16_bits(result[0]);
                        dst_px[1] = f32_to_f16_bits(result[1]);
                        dst_px[2] = f32_to_f16_bits(result[2]);
                        dst_px[3] = f32_to_f16_bits(result[3]);
                    }
                }
            }
            if wrote_opaque {
                self.maybe_opaque = true;
            }
        }
    }
}

/// 文档的 tile 网格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileGrid {
    tile_size: u32,
    width: u32,
    height: u32,
}

impl TileGrid {
    /// 构造（tile 边长必须是 [`ALLOWED_TILE_SIZES`] 之一）。
    pub fn new(tile_size: u32, width: u32, height: u32) -> Option<Self> {
        if !ALLOWED_TILE_SIZES.contains(&tile_size) {
            return None;
        }
        Some(Self {
            tile_size,
            width,
            height,
        })
    }

    /// tile 边长。
    pub const fn tile_size(&self) -> u32 {
        self.tile_size
    }

    /// 文档宽。
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// 文档高。
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// 横向 tile 数。
    pub fn tiles_x(&self) -> u32 {
        self.width.div_ceil(self.tile_size)
    }

    /// 纵向 tile 数。
    pub fn tiles_y(&self) -> u32 {
        self.height.div_ceil(self.tile_size)
    }

    /// tile 总数。
    pub fn tile_count(&self) -> usize {
        (self.tiles_x() * self.tiles_y()) as usize
    }

    /// 点所在 tile。
    pub fn key_of(&self, x: u32, y: u32) -> TileKey {
        TileKey::new(x / self.tile_size, y / self.tile_size)
    }

    /// 点（文档坐标）所在 tile，越界返回 None。
    pub fn key_at_point(&self, x: f64, y: f64) -> Option<TileKey> {
        if x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        Some(self.key_of(x as u32, y as u32))
    }

    /// tile 是否在文档内。
    pub fn contains(&self, key: TileKey) -> bool {
        key.x < self.tiles_x() && key.y < self.tiles_y()
    }

    /// tile 在文档坐标下的边界（裁剪到文档范围）。
    pub fn bounds(&self, key: TileKey) -> Bbox {
        let x0 = (key.x * self.tile_size).min(self.width) as f64;
        let y0 = (key.y * self.tile_size).min(self.height) as f64;
        let x1 = ((key.x + 1) * self.tile_size).min(self.width) as f64;
        let y1 = ((key.y + 1) * self.tile_size).min(self.height) as f64;
        Bbox::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// 与包围盒相交的 tile 集合（升序，确定性）。
    pub fn keys_for_bbox(&self, bbox: &Bbox) -> Vec<TileKey> {
        if bbox.w <= 0.0 || bbox.h <= 0.0 {
            return Vec::new();
        }
        let x0 = bbox.x.max(0.0);
        let y0 = bbox.y.max(0.0);
        let x1 = (bbox.x + bbox.w).min(self.width as f64);
        let y1 = (bbox.y + bbox.h).min(self.height as f64);
        if x1 <= x0 || y1 <= y0 {
            return Vec::new();
        }
        let start = self.key_of(x0.floor() as u32, y0.floor() as u32);
        let end = self.key_of(
            ((x1 - 1e-9).floor().max(0.0) as u32).min(self.width.saturating_sub(1)),
            ((y1 - 1e-9).floor().max(0.0) as u32).min(self.height.saturating_sub(1)),
        );
        let mut keys = Vec::new();
        for ty in start.y..=end.y {
            for tx in start.x..=end.x {
                keys.push(TileKey::new(tx, ty));
            }
        }
        keys
    }

    /// 全部 tile（升序）。
    pub fn all_keys(&self) -> Vec<TileKey> {
        let mut keys = Vec::new();
        for ty in 0..self.tiles_y() {
            for tx in 0..self.tiles_x() {
                keys.push(TileKey::new(tx, ty));
            }
        }
        keys
    }
}

/// Tile 缓存统计（设计文档 14.9 可观测性）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TileCacheStats {
    /// 命中次数。
    pub hits: u64,
    /// 未命中次数。
    pub misses: u64,
    /// 淘汰次数。
    pub evictions: u64,
    /// 当前占用字节。
    pub used_bytes: usize,
    /// 当前 tile 数。
    pub tiles: usize,
}

/// Tile 缓存：按字节预算做 LRU 淘汰，并支持视口淘汰（13.3）。
#[derive(Debug)]
pub struct TileCache {
    grid: TileGrid,
    tiles: HashMap<TileKey, Tile>,
    /// LRU 队列：(key, generation)。同一 key 可能存在多个旧 generation 副本。
    order: VecDeque<(TileKey, u64)>,
    /// 每个 key 最近一次被 touch 的 generation。
    last_touched: HashMap<TileKey, u64>,
    /// 单调递增的 generation 计数器。
    generation: u64,
    budget_bytes: usize,
    used_bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl TileCache {
    /// 以字节预算构造（预算至少容纳一个 tile）。
    pub fn new(grid: TileGrid, budget_bytes: usize) -> Self {
        let one_tile = (grid.tile_size() * grid.tile_size() * 4 * 2) as usize;
        Self {
            grid,
            tiles: HashMap::new(),
            order: VecDeque::new(),
            last_touched: HashMap::new(),
            generation: 0,
            budget_bytes: budget_bytes.max(one_tile),
            used_bytes: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    /// 网格。
    pub const fn grid(&self) -> &TileGrid {
        &self.grid
    }

    /// 当前 tile 数。
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// 字节预算。
    pub const fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// 调整字节预算（低于当前占用时立即按 LRU 淘汰）。
    pub fn set_budget(&mut self, budget_bytes: usize) {
        let one_tile = (self.grid.tile_size() * self.grid.tile_size() * 4 * 2) as usize;
        self.budget_bytes = budget_bytes.max(one_tile);
        self.evict_to_fit();
    }

    /// 统计。
    pub fn stats(&self) -> TileCacheStats {
        TileCacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            used_bytes: self.used_bytes,
            tiles: self.tiles.len(),
        }
    }

    /// 只读查询（不计入 LRU 顺序，命中计数 +1）。
    /// 只读判断某 tile 是否已在缓存中（不更新 LRU）。
    pub fn contains_key(&self, key: TileKey) -> bool {
        self.tiles.contains_key(&key)
    }

    /// 查看缓存中的 tile（不更新 LRU，但记入命中/未命中统计）。
    pub fn peek(&mut self, key: TileKey) -> Option<&Tile> {
        if self.tiles.contains_key(&key) {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        self.tiles.get(&key)
    }

    /// 查询并刷新 LRU 位置。
    pub fn get(&mut self, key: TileKey) -> Option<&Tile> {
        if self.tiles.contains_key(&key) {
            self.hits += 1;
            self.touch(key);
        } else {
            self.misses += 1;
        }
        self.tiles.get(&key)
    }

    /// 批量取出指定 key 集合对应的互不重叠可变瓦片引用（用于安全并行原地重合成）。
    pub fn tiles_mut_for_keys(
        &mut self,
        keys: &std::collections::HashSet<TileKey>,
    ) -> Vec<(TileKey, &mut Tile)> {
        self.tiles
            .iter_mut()
            .filter(|(k, _)| keys.contains(k))
            .map(|(&k, t)| (k, t))
            .collect()
    }

    /// 可写查询并刷新 LRU 位置。
    pub fn get_mut(&mut self, key: TileKey) -> Option<&mut Tile> {
        if self.tiles.contains_key(&key) {
            self.hits += 1;
            self.touch(key);
        } else {
            self.misses += 1;
        }
        self.tiles.get_mut(&key)
    }

    /// 插入或替换 tile，并按需淘汰 LRU。
    pub fn insert(&mut self, tile: Tile) {
        let key = tile.key();
        let bytes = tile.byte_len();
        if let Some(previous) = self.tiles.insert(key, tile) {
            self.used_bytes = self.used_bytes.saturating_sub(previous.byte_len());
        }
        self.used_bytes += bytes;
        self.touch(key);
        self.evict_to_fit();
    }

    /// 取出 tile。
    pub fn remove(&mut self, key: TileKey) -> Option<Tile> {
        let removed = self.tiles.remove(&key);
        if let Some(tile) = &removed {
            self.used_bytes = self.used_bytes.saturating_sub(tile.byte_len());
        }
        self.last_touched.remove(&key);
        removed
    }

    /// 失效若干 tile，返回实际移除数量。
    pub fn invalidate(&mut self, keys: &[TileKey]) -> usize {
        let mut removed = 0;
        for key in keys {
            if self.remove(*key).is_some() {
                removed += 1;
            }
        }
        removed
    }

    /// 视口淘汰：丢掉与视口不相交的 tile（13.3 `evict_outside_viewport`）。
    pub fn evict_outside_viewport(&mut self, viewport: &Bbox) -> usize {
        let doomed: Vec<TileKey> = self
            .tiles
            .keys()
            .copied()
            .filter(|key| {
                let bounds = self.grid.bounds(*key);
                bounds.x + bounds.w <= viewport.x
                    || bounds.x >= viewport.x + viewport.w
                    || bounds.y + bounds.h <= viewport.y
                    || bounds.y >= viewport.y + viewport.h
            })
            .collect();
        let removed = self.invalidate(&doomed);
        self.evictions += removed as u64;
        removed
    }

    /// 按 LRU 淘汰到目标字节数以下，返回淘汰数量（13.3 水位兜底用）。
    pub fn evict_to_bytes(&mut self, target_bytes: usize) -> usize {
        let mut evicted = 0;
        while self.used_bytes > target_bytes && !self.order.is_empty() {
            let Some((victim_key, victim_gen)) = self.order.pop_front() else {
                break;
            };
            if self.last_touched.get(&victim_key) != Some(&victim_gen) {
                continue;
            }
            if let Some(tile) = self.tiles.remove(&victim_key) {
                self.used_bytes = self.used_bytes.saturating_sub(tile.byte_len());
                self.evictions += 1;
                self.last_touched.remove(&victim_key);
                evicted += 1;
            }
        }
        evicted
    }

    /// 水位比例（`used / budget`，用于 13.3 的 90% 兜底判定）。
    pub fn watermark(&self) -> f64 {
        if self.budget_bytes == 0 {
            return 0.0;
        }
        self.used_bytes as f64 / self.budget_bytes as f64
    }

    /// 清空缓存。
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.order.clear();
        self.last_touched.clear();
        self.generation = 0;
        self.used_bytes = 0;
    }

    /// 已缓存 tile 的键（升序）。
    pub fn keys(&self) -> Vec<TileKey> {
        let mut keys: Vec<TileKey> = self.tiles.keys().copied().collect();
        keys.sort();
        keys
    }

    fn touch(&mut self, key: TileKey) {
        self.generation += 1;
        self.last_touched.insert(key, self.generation);
        self.order.push_back((key, self.generation));
        if self.order.len() > self.tiles.len().max(1) * 2 + 64 {
            self.compact_order();
        }
    }

    /// 压缩 order，移除所有 stale entry 及已删除 key 的记录。
    fn compact_order(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut new_order = VecDeque::with_capacity(self.tiles.len());
        for item in self.order.iter().rev() {
            if self.tiles.contains_key(&item.0) && seen.insert(item.0) {
                new_order.push_front(*item);
            }
        }
        self.order = new_order;
    }

    fn evict_to_fit(&mut self) {
        while self.used_bytes > self.budget_bytes && !self.order.is_empty() {
            let Some((victim_key, victim_gen)) = self.order.pop_front() else {
                break;
            };
            if self.last_touched.get(&victim_key) != Some(&victim_gen) {
                continue;
            }
            if let Some(tile) = self.tiles.remove(&victim_key) {
                self.used_bytes = self.used_bytes.saturating_sub(tile.byte_len());
                self.evictions += 1;
                self.last_touched.remove(&victim_key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> TileGrid {
        TileGrid::new(32, 100, 70).unwrap()
    }

    #[test]
    fn grid_geometry_is_consistent() {
        let grid = grid();
        assert_eq!(grid.tiles_x(), 4);
        assert_eq!(grid.tiles_y(), 3);
        assert_eq!(grid.tile_count(), 12);
        assert_eq!(grid.key_of(0, 0), TileKey::new(0, 0));
        assert_eq!(grid.key_of(99, 69), TileKey::new(3, 2));
        assert_eq!(grid.key_at_point(100.0, 0.0), None);
        assert_eq!(grid.key_at_point(0.0, 70.0), None);
        assert!(grid.contains(TileKey::new(3, 2)));
        assert!(!grid.contains(TileKey::new(4, 2)));

        let last = grid.bounds(TileKey::new(3, 2));
        assert_eq!(last, Bbox::new(96.0, 64.0, 4.0, 6.0));
    }

    #[test]
    fn keys_for_bbox_covers_intersections_only() {
        let grid = grid();
        assert_eq!(
            grid.keys_for_bbox(&Bbox::new(0.0, 0.0, 1.0, 1.0)),
            vec![TileKey::new(0, 0)]
        );
        assert_eq!(
            grid.keys_for_bbox(&Bbox::new(31.0, 31.0, 2.0, 2.0)),
            vec![
                TileKey::new(0, 0),
                TileKey::new(1, 0),
                TileKey::new(0, 1),
                TileKey::new(1, 1)
            ]
        );
        assert!(grid
            .keys_for_bbox(&Bbox::new(-50.0, -50.0, 10.0, 10.0))
            .is_empty());
        assert!(grid
            .keys_for_bbox(&Bbox::new(0.0, 0.0, 0.0, 10.0))
            .is_empty());
        assert_eq!(
            grid.keys_for_bbox(&Bbox::new(0.0, 0.0, 1000.0, 1000.0))
                .len(),
            12
        );
    }

    #[test]
    fn tile_pixels_round_trip_through_f16() {
        let mut tile = Tile::new(TileKey::new(0, 0), 4);
        assert!(tile.is_transparent());
        tile.set(1, 1, [0.25, 0.5, 0.75, 1.0]);
        let pixel = tile.get(1, 1);
        assert!((pixel[0] - 0.25).abs() < 1e-4);
        assert!((pixel[3] - 1.0).abs() < 1e-6);
        assert!(!tile.is_transparent());
        tile.set(9, 9, [1.0; 4]);
        assert_eq!(tile.get(9, 9), [0.0; 4]);
    }

    #[test]
    fn tile_blend_and_export() {
        let mut tile = Tile::new(TileKey::new(0, 0), 2);
        tile.fill([0.0, 0.0, 0.0, 1.0]);
        tile.blend_over(0, 0, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(tile.get(0, 0)[0], 1.0);
        assert_eq!(tile.get(1, 1)[0], 0.0);

        let rgba = tile.to_rgba8(None);
        assert_eq!(rgba.len(), 2 * 2 * 4);
        assert_eq!(&rgba[0..4], &[255, 255, 255, 255]);
        assert_eq!(&rgba[4..8], &[0, 0, 0, 255]);
    }

    #[test]
    fn cache_evicts_lru_within_budget() {
        let grid = grid();
        let tile_bytes = 32 * 32 * 4 * 2;
        let mut cache = TileCache::new(grid.clone(), tile_bytes * 2);
        for key in [TileKey::new(0, 0), TileKey::new(1, 0)] {
            cache.insert(Tile::new(key, 32));
        }
        assert!(cache.get(TileKey::new(0, 0)).is_some());
        cache.insert(Tile::new(TileKey::new(2, 0), 32));
        assert_eq!(cache.len(), 2);
        assert!(cache.peek(TileKey::new(0, 0)).is_some(), "最近使用者保留");
        assert!(
            cache.peek(TileKey::new(1, 0)).is_none(),
            "最久未使用者被淘汰"
        );
        let stats = cache.stats();
        assert_eq!(stats.evictions, 1);
        assert!(stats.used_bytes <= cache.budget_bytes());
    }

    #[test]
    fn cache_invalidate_and_viewport_eviction() {
        let grid = grid();
        let mut cache = TileCache::new(grid.clone(), 32 * 32 * 4 * 2 * 20);
        for key in grid.all_keys() {
            cache.insert(Tile::new(key, 32));
        }
        assert_eq!(cache.len(), 12);
        assert_eq!(
            cache.evict_outside_viewport(&Bbox::new(0.0, 0.0, 32.0, 32.0)),
            11
        );
        assert_eq!(cache.keys(), vec![TileKey::new(0, 0)]);
        assert_eq!(cache.invalidate(&[TileKey::new(0, 0)]), 1);
        assert!(cache.is_empty());
        assert_eq!(cache.stats().used_bytes, 0);
    }

    #[test]
    fn blit_rgba8_clips_to_tile() {
        let mut tile = Tile::new(TileKey::new(0, 0), 4);
        let patch = vec![255u8; 2 * 2 * 4];
        tile.blit_rgba8(-1, -1, 2, 2, &patch);
        assert_eq!(tile.get(0, 0)[3], 1.0);
        assert!(!tile.is_transparent());
        let mut tile = Tile::new(TileKey::new(0, 0), 2);
        tile.blit_rgba8(1, 1, 4, 4, &patch);
        assert_eq!(tile.get(1, 1)[3], 1.0);
        assert_eq!(tile.get(0, 0)[3], 0.0);
    }

    #[test]
    fn evict_to_bytes_respects_target_and_reports_watermark() {
        let grid = TileGrid::new(32, 128, 64).unwrap();
        let mut cache = TileCache::new(grid.clone(), 4 * 32 * 32 * 4 * 2);
        for key in [
            TileKey::new(0, 0),
            TileKey::new(1, 0),
            TileKey::new(2, 0),
            TileKey::new(3, 0),
        ] {
            cache.insert(Tile::from_f32(key, 32, &vec![0.5f32; 32 * 32 * 4]).unwrap());
        }
        assert_eq!(cache.len(), 4);
        assert!((cache.watermark() - 1.0).abs() < 1e-9);

        let evicted = cache.evict_to_bytes(2 * 32 * 32 * 4 * 2);
        assert_eq!(evicted, 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.keys(), vec![TileKey::new(2, 0), TileKey::new(3, 0)]);
        assert!((cache.watermark() - 0.5).abs() < 1e-9);

        let removed = cache.evict_outside_viewport(&Bbox::new(0.0, 0.0, 96.0, 32.0));
        assert_eq!(removed, 1, "只保留 (2,0)：(3,0) 在视口外");
        assert_eq!(cache.len(), 1);
        assert!(cache.stats().evictions >= 3);
    }

    #[test]
    fn rgba8_cache_hit_mismatch_and_invalidation() {
        let mut tile = Tile::new(TileKey::new(0, 0), 8);
        tile.set(1, 2, [0.25, 0.5, 0.125, 0.5]);
        let white = Some([255, 255, 255, 255]);
        let expected_white = tile.to_rgba8(white);
        assert_eq!(
            tile.get_or_init_rgba8(white),
            Some(expected_white.as_slice())
        );
        assert_eq!(tile.get_or_init_rgba8(None), None, "不同背景色应回退");

        // 任意写入必须清空懒缓存，避免读到旧像素
        tile.set(1, 2, [0.8, 0.1, 0.2, 1.0]);
        let expected_after_set = tile.to_rgba8(None);
        assert_eq!(
            tile.get_or_init_rgba8(None),
            Some(expected_after_set.as_slice())
        );

        tile.fill([0.0, 0.0, 0.0, 0.0]);
        assert_eq!(
            tile.get_or_init_rgba8(white),
            Some(tile.to_rgba8(white).as_slice())
        );

        let row = [0.5f32, 0.25, 0.75, 1.0, 0.1, 0.2, 0.3, 0.5];
        tile.write_row_f32(0, 0, &row);
        assert_eq!(
            tile.get_or_init_rgba8(None),
            Some(tile.to_rgba8(None).as_slice())
        );

        tile.blit_rgba8(0, 0, 2, 1, &[255, 0, 0, 255, 0, 255, 0, 128]);
        assert_eq!(
            tile.get_or_init_rgba8(white),
            Some(tile.to_rgba8(white).as_slice())
        );
    }

    #[test]
    fn patch_rect_f32_keeps_rgba8_cache_bit_exact() {
        let key = TileKey { x: 0, y: 0 };
        let mut tile = Tile::new(key, 32);
        let bg = Some([255, 255, 255, 255]);
        // Warm rgba8_cache while tile is transparent
        let _ = tile.get_or_init_rgba8(bg).expect("init cache");

        // Patch a 6x5 sub-rect with mixed opaque/semi-transparent pixels
        let mut sub = vec![0.0f32; 6 * 5 * 4];
        for i in 0..(6 * 5) {
            let a = (i as f32 + 1.0) / 30.0;
            sub[i * 4] = 0.7 * a;
            sub[i * 4 + 1] = 0.25 * a;
            sub[i * 4 + 2] = 0.1 * a;
            sub[i * 4 + 3] = a;
        }
        tile.patch_rect_f32(7, 9, 6, 5, &sub);

        let cached = tile.get_or_init_rgba8(bg).expect("cache hit").to_vec();
        let fresh = tile.to_rgba8(bg);
        assert_eq!(
            cached, fresh,
            "in-place patched rgba8_cache must be bit-exact with fresh to_rgba8"
        );

        // Verify read_rect_f32 round-trip matches f16 pixels
        let mut readback = vec![0.0f32; 6 * 5 * 4];
        tile.read_rect_f32(7, 9, 6, 5, &mut readback);
        for (i, (&orig, &rb)) in sub.iter().zip(readback.iter()).enumerate() {
            assert_eq!(
                f16_bits_to_f32(f32_to_f16_bits(orig)).to_bits(),
                rb.to_bits(),
                "mismatch at element {i}"
            );
        }
    }
}
