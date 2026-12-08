//! **行区间并行的公共设施**（只用标准库；`wasm32` 上线程代码整体不参与编译）。

/// **并行任务的最小像素数**：低于它时线程创建与每块的固定开销盖过收益。
pub(crate) const PARALLEL_MIN_PIXELS: usize = 128 * 128;

/// **worker 上限**：避免在超高核数机器上把区域切得过碎、内存峰值失控。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_WORKERS: usize = 16;

/// **渲染分块的最小行数**：块太薄时"每块都要重新解析对象/分配缓冲"的固定成本会反噬。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MIN_BAND_ROWS: u32 = 24;

/// 把 `height` 行切成至多 `workers` 块（前面的块各多一行 ⇒ 覆盖完整、与调度无关的确定性切法）。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn split_bands(height: u32, workers: usize) -> Vec<(u32, u32)> {
    let count = workers.min(height as usize).max(1);
    let base = height / count as u32;
    let extra = height % count as u32;
    let mut bands = Vec::with_capacity(count);
    let mut row = 0u32;
    for index in 0..count {
        let rows = base + if (index as u32) < extra { 1 } else { 0 };
        if rows == 0 {
            continue;
        }
        bands.push((row, rows));
        row += rows;
    }
    bands
}

/// 把 `out`（`height` 行、每行 `row_bytes` 字节）按行切成至多 `workers` 个连续块，
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn for_each_band_mut(
    height: usize,
    row_bytes: usize,
    workers: usize,
    out: &mut [u8],
    encode: impl Fn(usize, usize, &mut [u8]) + Sync,
) -> usize {
    debug_assert_eq!(out.len(), height.saturating_mul(row_bytes));
    let mut jobs: Vec<(&mut [u8], usize, usize)> = Vec::new();
    {
        let bands = split_bands(height as u32, workers);
        jobs.reserve(bands.len());
        let mut rest: &mut [u8] = out;
        for (row_start, rows) in bands {
            let len = rows as usize * row_bytes;
            let (head, tail) = rest.split_at_mut(len);
            jobs.push((head, row_start as usize, rows as usize));
            rest = tail;
        }
    }
    let blocks = jobs.len();
    std::thread::scope(|scope| {
        for (line, row_start, rows) in jobs {
            let encode = &encode;
            scope.spawn(move || encode(row_start, rows, line));
        }
    });
    blocks
}

/// 把 `[row_start, row_start + rows)` 行的像素**逐像素量化到 f16 再编码**成显示空间 u8。
pub fn encode_quantized_rows(
    source: &[f32],
    destination: &mut [u8],
    row_start: usize,
    rows: usize,
    width: usize,
    bg_linear: Option<crate::color::LinearRgba>,
) {
    let table = crate::color::srgb_encode_u8_table();
    let bg_bytes = bg_linear
        .map(|bg| crate::color::linear_premul_to_u8x4_u8lut(table, bg))
        .unwrap_or([0, 0, 0, 0]);
    for row in 0..rows {
        let y = row_start + row;
        let src = &source[y * width * 4..(y + 1) * width * 4];
        let dst = &mut destination[row * width * 4..(row + 1) * width * 4];
        crate::simd::encode_quantized_row_simd(src, dst, table, bg_linear, bg_bytes);
    }
}

/// **★★★ 量化的**单点真值 ✗ ★★★**（**第 759 轮 ✓；**目标第 11 条余项 ✓）
#[inline]
#[must_use]
pub fn encode_quantized_pixel(
    source: &[f32],
    pixel_index: usize,
    table: &[f32; crate::color::SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<crate::color::LinearRgba>,
) -> [u8; 4] {
    let base = pixel_index * 4;
    let pixel = [
        crate::half::quantize_f16(source[base]),
        crate::half::quantize_f16(source[base + 1]),
        crate::half::quantize_f16(source[base + 2]),
        crate::half::quantize_f16(source[base + 3]),
    ];
    match bg_linear {
        Some(bg) => crate::color::composite_over_linear_with(table, pixel, bg),
        None => crate::color::linear_premul_to_u8x4_with(table, pixel),
    }
}

/// **★ 「量化」这一段的**内部分布**✗ ★**（第 182 轮 ✓；**阶段一第 2 条的成本调查 ✓）。
#[cfg(all(test, not(target_arch = "wasm32")))]
mod split_probe {
    use super::*;
    use std::hint::black_box;
    use std::time::Instant;

    #[test]
    fn f16_share_of_the_quantize_stage() {
        let width = 1024usize;
        let rows = 1024usize;
        let pixels = width * rows;
        let source: Vec<f32> = (0..pixels * 4)
            .map(|i| ((i % 977) as f32) / 977.0)
            .collect();
        let mut destination = vec![0u8; pixels * 4];
        let bg: Option<crate::color::LinearRgba> = None;

        encode_quantized_rows(&source, &mut destination, 0, rows, width, bg);

        let t0 = Instant::now();
        let mut sink = 0.0f32;
        for pixel in source.chunks_exact(4) {
            sink += crate::half::quantize_f16(black_box(pixel[0]));
            sink += crate::half::quantize_f16(black_box(pixel[1]));
            sink += crate::half::quantize_f16(black_box(pixel[2]));
            sink += crate::half::quantize_f16(black_box(pixel[3]));
        }
        let f16_only = t0.elapsed();
        black_box(sink);

        let t1 = Instant::now();
        encode_quantized_rows(&source, &mut destination, 0, rows, width, bg);
        let whole = t1.elapsed();
        black_box(&destination);

        let share = f16_only.as_secs_f64() / whole.as_secs_f64();
        println!(
            "SPLIT 像素={pixels} f16往返={:.3}ms 整条={:.3}ms ⇒ f16占={:.1}%",
            f16_only.as_secs_f64() * 1000.0,
            whole.as_secs_f64() * 1000.0,
            share * 100.0
        );
    }
}
