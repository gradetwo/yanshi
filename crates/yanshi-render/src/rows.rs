//! **行区间并行的公共设施**（只用标准库；`wasm32` 上线程代码整体不参与编译）。
//!
//! 全 crate 有三处按行并行的大循环 —— 渲染分带（`render::parallel_impl`）、输出量化
//! （[`crate::Buffer::to_rgba8`]）与高斯模糊（`filter::gaussian_blur` 的两向卷积）——
//! 它们共用这里的分带切法与并发上限，避免"各处各写一个 16，日后悄悄漂移"。
//!
//! **顺序无关性的根据**（与 `render::parallel_impl` 的说明一致）：
//! * 每个 worker 拿到的是**互不重叠**的行切片（`split_at_mut` 保证）；
//! * 每个输出字节只由它自己那一行的像素决定，没有跨行求和/累加；
//! * 因此"谁先算完、以什么顺序拼回"都不改变任何字节，也没有浮点规约的舍入问题。
//!
//! `wasm32-unknown-unknown` 没有共享内存线程 ⇒ 本模块的并行部分被 `#[cfg]` 掉，
//! 调用方在 wasm 上回退到原来的**串行**循环，逐字节一致。
//!
//! 本模块还放着输出量化的**逐像素实现** [`encode_quantized_rows`]：它不按目标门控
//! （wasm 也编译），原生并行版与 wasm 串行版共用同一份 ⇒ 原生判据能直接跑到 wasm
//! 分支所用的代码，且 wasm 上不再需要"先复制整幅 f32 再就地量化"。

/// **并行任务的最小像素数**：低于它时线程创建与每块的固定开销盖过收益。
///
/// 这是本 crate 的**唯一**阈值：渲染分带（`render::parallel_impl` 的分派）与
/// [`crate::Buffer::to_rgba8`] 的输出量化都读它。128² = 16384 像素的依据是**实测**
/// （release、4 核、不透明白底、同进程交替 best-of-5）：128² 上串行 1.33ms → 4 worker
/// 0.74ms（1.80×），256² 上 5.39ms → 2.33ms（2.31×），4K 上 0.67s → 0.27s（2.48×），
/// 8K 上 2.86s → 1.12s（2.54×）；64²（4096 像素）串行本身只有约 0.33ms，线程创建
pub(crate) const PARALLEL_MIN_PIXELS: usize = 128 * 128;

/// **worker 上限**：避免在超高核数机器上把区域切得过碎、内存峰值失控。
///
/// `buffer_pool::MAX_POOLED_BUFFERS` 也按这个上限取值（见那里的说明）。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_WORKERS: usize = 16;

/// **渲染分块的最小行数**：块太薄时"每块都要重新解析对象/分配缓冲"的固定成本会反噬。
///
/// 只用于渲染分带；输出量化的每块固定成本小得多，不需要这么厚的块。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MIN_BAND_ROWS: u32 = 24;

/// 把 `height` 行切成至多 `workers` 块（前面的块各多一行 ⇒ 覆盖完整、与调度无关的确定性切法）。
///
/// 返回值之和恒等于 `height`（`height == 0` 时为空）；块数 = `min(workers, height)`。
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
/// 用 **scoped 线程**并行执行 `encode(row_start, rows, 本块的行切片)`；返回实际块数。
///
/// * `scope` 结束即汇合 ⇒ 返回后 `out` 已完整写好；
/// * `blocks == 1` 表示只用了一个块（调用方在启动前就按阈值/核数决定不并行）。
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
///
/// 这是输出量化的**唯一逐像素实现**：原生并行版（`render::parallel_impl`）与 wasm 串行版
///
/// **不复制整幅 f32**：直接在调用方给的 `source`（原始缓冲的像素切片）上按行取切片，
/// 边量化边写入 `destination` 的对应行。旧 wasm 实现先 `buffer.crop(&buffer.bbox())`
/// 被删掉之后的落点。
///
/// 本函数**不按目标门控**（`wasm32` 也编译），因此原生测试能直接跑到与 wasm 分支
/// **同一份**代码，不是"另一套等价实现"。
///
/// 任何字节（顺序无关性的根据见本模块文档）。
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
///
///         ＋ **∴ ④ 返回 4 字节** ✓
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
///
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
        //
        //   **⇒ 要看就：**`cargo test -p yanshi-render --lib rows:: -- --nocapture` ✓
    }
}
