//! **直方图统计**（纯函数，无 IO）：对 RGBA8 像素算每通道 256 桶计数、

/// 一条通道（或亮度）的 256 桶摘要。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelSummary {
    /// 算术均值（0..255 标度，f64）。
    pub mean: f64,
    /// 最小非空桶（空直方图时为 0）。
    pub min: u8,
    /// 最大非空桶（空直方图时为 0）。
    pub max: u8,
    /// 第 5 百分位（下分位口径，见模块文档）。
    pub p5: u8,
    /// 中位数（第 50 百分位，下分位口径）。
    pub median: u8,
    /// 第 95 百分位（下分位口径）。
    pub p95: u8,
}

/// 一幅 RGBA8 图的直方图：每通道 256 桶 + 亮度桶 + 像素数。
#[derive(Debug, Clone, PartialEq)]
pub struct Histogram {
    /// 红通道桶。
    pub r: [u64; 256],
    /// 绿通道桶。
    pub g: [u64; 256],
    /// 蓝通道桶。
    pub b: [u64; 256],
    /// alpha 通道桶。
    pub a: [u64; 256],
    /// 亮度桶（整数 Rec.601，见模块文档）。
    pub luma: [u64; 256],
    /// 参与统计的像素数（不足 4 字节的尾巴不计）。
    pub count: u64,
}

/// 由桶求第 `percent` 百分位（下分位口径）：最小的、累计计数 ≥ ⌈percent/100·count⌉ 的桶值。
pub fn percentile(buckets: &[u64; 256], count: u64, percent: u32) -> u8 {
    if count == 0 || percent == 0 || percent > 100 {
        return 0;
    }
    let rank = (u128::from(percent) * u128::from(count)).div_ceil(100) as u64;
    let mut cumulative = 0u64;
    for (value, bucket) in buckets.iter().enumerate() {
        cumulative += bucket;
        if cumulative >= rank {
            return value as u8;
        }
    }
    255
}

/// 由桶算摘要（均值／极值／p5／中位数／p95）。
pub fn summarize(buckets: &[u64; 256], count: u64) -> ChannelSummary {
    if count == 0 {
        return ChannelSummary {
            mean: 0.0,
            min: 0,
            max: 0,
            p5: 0,
            median: 0,
            p95: 0,
        };
    }
    let mut weighted = 0u128;
    let mut min = 0u8;
    let mut max = 0u8;
    let mut seen_any = false;
    for (value, bucket) in buckets.iter().enumerate() {
        if *bucket == 0 {
            continue;
        }
        if !seen_any {
            min = value as u8;
            seen_any = true;
        }
        max = value as u8;
        weighted += u128::from(value as u64) * u128::from(*bucket);
    }
    ChannelSummary {
        mean: weighted as f64 / count as f64,
        min,
        max,
        p5: percentile(buckets, count, 5),
        median: percentile(buckets, count, 50),
        p95: percentile(buckets, count, 95),
    }
}

struct LocalBuckets {
    r: [u32; 256],
    g: [u32; 256],
    b: [u32; 256],
    a: [u32; 256],
    luma: [u32; 256],
}

fn accumulate_histogram_u32(pixels: &[u8]) -> LocalBuckets {
    let mut out = LocalBuckets {
        r: [0u32; 256],
        g: [0u32; 256],
        b: [0u32; 256],
        a: [0u32; 256],
        luma: [0u32; 256],
    };
    let mut r1 = [0u32; 256];
    let mut g1 = [0u32; 256];
    let mut b1 = [0u32; 256];
    let mut l1 = [0u32; 256];
    let mut prev_a = 255u8;
    let mut run_a = 0u32;

    let mut chunks = pixels.chunks_exact(8);
    for pair in &mut chunks {
        let (r0, g0, b0, a0) = (pair[0], pair[1], pair[2], pair[3]);
        let (ra, ga, ba, a1) = (pair[4], pair[5], pair[6], pair[7]);
        out.r[usize::from(r0)] += 1;
        r1[usize::from(ra)] += 1;
        out.g[usize::from(g0)] += 1;
        g1[usize::from(ga)] += 1;
        out.b[usize::from(b0)] += 1;
        b1[usize::from(ba)] += 1;
        let y0 = (299 * u32::from(r0) + 587 * u32::from(g0) + 114 * u32::from(b0) + 500) / 1000;
        let y1 = (299 * u32::from(ra) + 587 * u32::from(ga) + 114 * u32::from(ba) + 500) / 1000;
        out.luma[y0 as usize] += 1;
        l1[y1 as usize] += 1;
        if a0 == prev_a && a1 == prev_a {
            run_a += 2;
        } else {
            if a0 == prev_a {
                run_a += 1;
            } else {
                out.a[usize::from(prev_a)] += run_a;
                prev_a = a0;
                run_a = 1;
            }
            if a1 == prev_a {
                run_a += 1;
            } else {
                out.a[usize::from(prev_a)] += run_a;
                prev_a = a1;
                run_a = 1;
            }
        }
    }
    for pixel in chunks.remainder().chunks_exact(4) {
        let (r, g, b, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
        out.r[usize::from(r)] += 1;
        out.g[usize::from(g)] += 1;
        out.b[usize::from(b)] += 1;
        if a == prev_a {
            run_a += 1;
        } else {
            out.a[usize::from(prev_a)] += run_a;
            prev_a = a;
            run_a = 1;
        }
        let luma = (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000;
        out.luma[luma as usize] += 1;
    }
    if run_a > 0 {
        out.a[usize::from(prev_a)] += run_a;
    }
    for i in 0..256 {
        out.r[i] += r1[i];
        out.g[i] += g1[i];
        out.b[i] += b1[i];
        out.luma[i] += l1[i];
    }
    out
}

fn merge_u32_buckets(dst: &mut Histogram, src: &LocalBuckets) {
    for i in 0..256 {
        dst.r[i] += u64::from(src.r[i]);
        dst.g[i] += u64::from(src.g[i]);
        dst.b[i] += u64::from(src.b[i]);
        dst.a[i] += u64::from(src.a[i]);
        dst.luma[i] += u64::from(src.luma[i]);
    }
}

/// 对 RGBA8 字节（行优先、每像素 4 字节）算直方图。
pub fn histogram_rgba8(pixels: &[u8]) -> Histogram {
    let pixel_count = pixels.len() / 4;
    let aligned = &pixels[..pixel_count * 4];
    let mut histogram = Histogram {
        r: [0; 256],
        g: [0; 256],
        b: [0; 256],
        a: [0; 256],
        luma: [0; 256],
        count: pixel_count as u64,
    };
    if pixel_count == 0 {
        return histogram;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && pixel_count >= crate::rows::PARALLEL_MIN_PIXELS {
            let chunk_pixels = pixel_count.div_ceil(workers).min(u32::MAX as usize);
            let chunk_bytes = chunk_pixels * 4;
            let partials: Vec<_> = std::thread::scope(|scope| {
                let handles: Vec<_> = aligned
                    .chunks(chunk_bytes)
                    .map(|chunk| scope.spawn(move || accumulate_histogram_u32(chunk)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("histogram worker panicked"))
                    .collect()
            });
            for partial in &partials {
                merge_u32_buckets(&mut histogram, partial);
            }
            return histogram;
        }
    }
    let max_u32_bytes = (u32::MAX as usize).min(1 << 28) * 4;
    for chunk in aligned.chunks(max_u32_bytes) {
        let partial = accumulate_histogram_u32(chunk);
        merge_u32_buckets(&mut histogram, &partial);
    }
    histogram
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 半黑半白（4 黑 + 4 白，alpha 全 255）：断精确桶值与摘要。
    #[test]
    fn half_black_half_white_exact_buckets_and_summary() {
        let mut pixels = Vec::new();
        for _ in 0..4 {
            pixels.extend_from_slice(&[0, 0, 0, 255]);
        }
        for _ in 0..4 {
            pixels.extend_from_slice(&[255, 255, 255, 255]);
        }
        let histogram = histogram_rgba8(&pixels);
        assert_eq!(histogram.count, 8);
        for buckets in [&histogram.r, &histogram.g, &histogram.b, &histogram.luma] {
            assert_eq!(buckets[0], 4, "黑半应恰好 4 个落在 0 桶");
            assert_eq!(buckets[255], 4, "白半应恰好 4 个落在 255 桶");
            assert_eq!(buckets.iter().sum::<u64>(), 8, "每通道桶总和必须等于像素数");
        }
        assert_eq!(histogram.a[255], 8);
        assert_eq!(histogram.a.iter().sum::<u64>(), 8);
        let summary = summarize(&histogram.r, histogram.count);
        assert_eq!(summary.mean, 127.5);
        assert_eq!(summary.min, 0);
        assert_eq!(summary.max, 255);
        assert_eq!(summary.p5, 0);
        assert_eq!(summary.median, 0);
        assert_eq!(summary.p95, 255);
    }

    /// 已知线性渐变：r = 0..=255 各恰好一个像素（g=b=0，a=255）。
    #[test]
    fn linear_gradient_exact_buckets_and_summary() {
        let mut pixels = Vec::new();
        for value in 0..=255u8 {
            pixels.extend_from_slice(&[value, 0, 0, 255]);
        }
        let histogram = histogram_rgba8(&pixels);
        assert_eq!(histogram.count, 256);
        for (value, bucket) in histogram.r.iter().enumerate() {
            assert_eq!(*bucket, 1, "渐变里 r={value} 应恰好出现 1 次");
        }
        assert_eq!(histogram.g[0], 256);
        assert_eq!(histogram.b[0], 256);
        assert_eq!(histogram.a[255], 256);
        assert_eq!(histogram.luma.iter().sum::<u64>(), 256);
        assert_eq!(histogram.luma[76], 3, "亮度 76 的纯红像素应恰为 3 个");
        assert_eq!(histogram.luma[0], 2, "亮度 0 的 r 取值应为 0..=1 共 2 个");
        let summary = summarize(&histogram.r, histogram.count);
        assert_eq!(summary.mean, 127.5);
        assert_eq!(summary.min, 0);
        assert_eq!(summary.max, 255);
        assert_eq!(summary.p5, 12);
        assert_eq!(summary.median, 127);
        assert_eq!(summary.p95, 243);
        let green = summarize(&histogram.g, histogram.count);
        assert_eq!(green.mean, 0.0);
        assert_eq!(green.median, 0);
        assert_eq!(green.max, 0);
    }

    /// 空输入与残缺尾巴：不 panic，count 只计完整像素。
    #[test]
    fn empty_and_trailing_bytes_are_safe() {
        let empty = histogram_rgba8(&[]);
        assert_eq!(empty.count, 0);
        assert_eq!(summarize(&empty.r, 0).mean, 0.0);
        let partial = histogram_rgba8(&[10, 20, 30]);
        assert_eq!(partial.count, 0, "不足 4 字节不算一个像素");
    }
}
