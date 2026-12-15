//! **图像统计层**（期 4 D3 前置，纯函数，无 IO）：对 RGBA8 代理图算

#[cfg(test)]
use crate::color::srgb_decode_extended;
use crate::color::srgb_decode_table;

/// C1 阶段 1（S1+S2，见 C1-WB-REDESIGN.md §4.3）：白平衡锚点信号带
pub const WB_ANCHOR_LUMA_BAND: (f32, f32) = (0.02, 0.5);

/// C1 阶段 1（S2）：Planck 前置门 δ——候选像素先过 Planck 轴距离门
pub const WB_ANCHOR_PLANCK_DELTA: f32 = 0.12;

/// C1 阶段 3：白平衡锚点参数（信号带 + Planck 门），供标定实验传参。
#[derive(Debug, Clone, Copy)]
pub struct WbAnchorParams {
    /// 信号带（线性亮度，Rec.709），缺省 `WB_ANCHOR_LUMA_BAND`。
    pub luma_band: (f32, f32),
    /// Planck 前置门 δ，缺省 `WB_ANCHOR_PLANCK_DELTA`。
    pub planck_delta: f32,
}

impl Default for WbAnchorParams {
    fn default() -> Self {
        Self {
            luma_band: WB_ANCHOR_LUMA_BAND,
            planck_delta: WB_ANCHOR_PLANCK_DELTA,
        }
    }
}

/// C1 阶段 1：log-chromaticity 对数地板——任一通道低于此值者不算
pub const WB_ANCHOR_LOG_FLOOR: f32 = 0.005;

const WB_CHROMA_HIST_LO: f32 = -5.2;
const WB_CHROMA_HIST_WIDTH: f32 = 0.001;
const WB_CHROMA_HIST_BINS: usize = 10400;
const WB_SPREAD_HIST_BINS: usize = 10400;

/// 噪声估计的校准系数 κ（期 4 D3 标定常数）。
pub const NOISE_KAPPA: f32 = 1.0;

/// 一幅 RGBA8 图的统计量（期 4 D3，供 `auto_retouch` 估计器用）。
#[derive(Debug, Clone)]
pub struct ImageStats {
    /// 统计图宽（代理图）。
    pub width: u32,
    /// 统计图高（代理图）。
    pub height: u32,
    /// 参与统计的像素数（alpha > 0 者）。
    pub count: usize,
    /// 显示亮度 p0.1（0–255 字节标度）。
    pub luma_p01: u8,
    /// 显示亮度 p1（0–255 字节标度）。
    pub luma_p1: u8,
    /// 显示亮度 p5（0–255 字节标度，逆光场景分类用）。
    pub luma_p5: u8,
    /// 显示亮度 p25（0–255 字节标度）。
    pub luma_p25: u8,
    /// 显示亮度 p50（0–255 字节标度）。
    pub luma_p50: u8,
    /// 显示亮度 p75（0–255 字节标度）。
    pub luma_p75: u8,
    /// 显示亮度 p95（0–255 字节标度，逆光场景分类用）。
    pub luma_p95: u8,
    /// 显示亮度 p99（0–255 字节标度）。
    pub luma_p99: u8,
    /// 显示亮度 p99.9（0–255 字节标度）。
    pub luma_p999: u8,
    /// 显示亮度 ≤ 2 的像素比（暗部 clip）。
    pub clip_low_ratio: f32,
    /// 显示亮度 ≥ 253 的像素比（亮部 clip）。
    pub clip_high_ratio: f32,
    /// 分通道 ≥ 253 的像素比（[R, G, B]）。
    pub channel_clip_high: [f32; 3],
    /// 线性亮度 p0.1（0–1 线性标度；A-03 黑点用——金黑点 ≈ 线性 p0.1，
    pub linear_p01: f32,
    /// 线性亮度 p0.2（0–1 线性标度；曝光缩放与 EOTF 均为单调变换，
    pub linear_p02: f32,
    /// 线性亮度 p5（0–1 线性标度）。
    pub linear_p5: f32,
    /// 线性亮度 p25（0–1 线性标度；曝光后显示 p25 同上理，影调用）。
    pub linear_p25: f32,
    /// 线性亮度 p50（0–1 线性标度，曝光估值用）。
    pub linear_p50: f32,
    /// 线性亮度 p95（0–1 线性标度）。
    pub linear_p95: f32,
    /// 线性亮度 p99（0–1 线性标度；曝光高光护栏的回退锚：P99.5 饱和或
    pub linear_p99: f32,
    /// 线性亮度 p99.5（0–1 线性标度，曝光高光护栏用）。
    pub linear_p995: f32,
    /// 线性亮度 p99.8（0–1 线性标度；曝光后显示白点同黑点理）。
    pub linear_p998: f32,
    /// 平均饱和度 S̄（HSV，0–1）。
    pub mean_saturation: f32,
    /// 饱和度 p90（HSV，0–1）。
    pub saturation_p90: f32,
    /// 36 桶色相直方图（每桶 10°，S·V 加权，归一化和为 1；权重
    pub hue_histogram: [f32; 36],
    /// 肤色代理占比（色相 [8°, 50°]、S [0.15, 0.75]、V [0.15, 0.95]；
    pub skin_proxy_ratio: f32,
    /// C1 阶段 1（S1+S2）：白平衡锚点像素数——信号带内过 Planck 门
    pub wb_anchor_count: usize,
    /// C1 阶段 1：信号带内像素数（锚点召回率的分母；为 0 时
    pub wb_anchor_band_count: usize,
    /// C1 阶段 1：锚点召回率 = 锚点数 / 信号带内像素数（S2 前置后
    pub wb_anchor_inlier_ratio: f32,
    /// C1 阶段 1：锚点集 (u, v) = (ln(R/G), ln(B/G)) 的逐轴中位
    pub wb_anchor_chroma_median: [f32; 2],
    /// C1 阶段 1：锚点集色度散布 = 锚点像素的 max(|u−u中位|,
    pub wb_anchor_chroma_spread: f32,
    /// C1 阶段 1：实际采用的信号带（回带以便复核）。
    pub wb_anchor_luma_band: (f32, f32),
    /// 暗通道均值（显示空间 min(R, G, B)/255 的均值，与
    pub dark_mean: f32,
    /// 暗通道 p10（显示空间 min(R, G, B)/255 的低百分位，去雾第二证据：
    pub dark_p10: f32,
    /// 微对比量 E：显示亮度（0–1）的平均 |Laplacian|（代理图，
    pub micro_contrast: f32,
    /// 高频比：半径 1 高通能量 / 半径 4 高通能量（盒式模糊近似，
    pub hf_ratio: f32,
}

impl ImageStats {
    /// 全零统计（空图时返回，调用方须先判 count 再用估计器）。
    fn zero(width: u32, height: u32) -> Self {
        ImageStats {
            width,
            height,
            count: 0,
            luma_p01: 0,
            luma_p1: 0,
            luma_p5: 0,
            luma_p25: 0,
            luma_p50: 0,
            luma_p75: 0,
            luma_p95: 0,
            luma_p99: 0,
            luma_p999: 0,
            clip_low_ratio: 0.0,
            clip_high_ratio: 0.0,
            channel_clip_high: [0.0; 3],
            linear_p01: 0.0,
            linear_p02: 0.0,
            linear_p5: 0.0,
            linear_p25: 0.0,
            linear_p50: 0.0,
            linear_p95: 0.0,
            linear_p99: 0.0,
            linear_p995: 0.0,
            linear_p998: 0.0,
            mean_saturation: 0.0,
            saturation_p90: 0.0,
            hue_histogram: [0.0; 36],
            skin_proxy_ratio: 0.0,
            wb_anchor_count: 0,
            wb_anchor_band_count: 0,
            wb_anchor_inlier_ratio: 0.0,
            wb_anchor_chroma_median: [0.0; 2],
            wb_anchor_chroma_spread: 0.0,
            wb_anchor_luma_band: WB_ANCHOR_LUMA_BAND,
            dark_mean: 0.0,
            dark_p10: 0.0,
            micro_contrast: 0.0,
            hf_ratio: 0.0,
        }
    }
}

fn bucket_percentile(buckets: &[u64; 256], count: u64, p: f64) -> u8 {
    if count == 0 || p.is_nan() || p <= 0.0 || p > 100.0 {
        return 0;
    }
    let rank = ((p / 100.0) * count as f64).ceil().max(1.0) as u64;
    let mut cumulative = 0u64;
    for (value, bucket) in buckets.iter().enumerate() {
        cumulative += bucket;
        if cumulative >= rank {
            return value as u8;
        }
    }
    255
}

fn log_lin_table() -> &'static [f64; 256] {
    static LUT: std::sync::OnceLock<[f64; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let decode = srgb_decode_table();
        std::array::from_fn(|i| {
            let v = f64::from(decode[i]);
            if v > 0.0 {
                libm::log(v)
            } else {
                f64::NEG_INFINITY
            }
        })
    })
}

#[cfg(test)]
fn sorted_percentile(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() || p.is_nan() || p <= 0.0 || p > 100.0 {
        return 0.0;
    }
    let rank = ((p / 100.0) * sorted.len() as f32).ceil().max(1.0) as usize;
    sorted[(rank - 1).min(sorted.len() - 1)]
}

fn percentile_in_place(values: &mut [f32], p: f32) -> f32 {
    if values.is_empty() || p.is_nan() || p <= 0.0 || p > 100.0 {
        return 0.0;
    }
    let rank = ((p / 100.0) * values.len() as f32).ceil().max(1.0) as usize;
    let idx = (rank - 1).min(values.len() - 1);
    *values.select_nth_unstable_by(idx, f32::total_cmp).1
}

/// Computes a single percentile in `O(N)` for finite non-negative `f32` slices.
fn percentile_nonneg_in_place(values: &mut [f32], p: f32) -> f32 {
    if values.is_empty() || p.is_nan() || p <= 0.0 || p > 100.0 {
        return 0.0;
    }
    let rank = ((p / 100.0) * values.len() as f32).ceil().max(1.0) as usize;
    let idx = (rank - 1).min(values.len() - 1);
    *values
        .select_nth_unstable_by(idx, |a, b| a.to_bits().cmp(&b.to_bits()))
        .1
}

fn display_luma_byte(r: u8, g: u8, b: u8) -> u8 {
    ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000) as u8
}

fn display_luma_f32(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

const UNIT_BUCKET_COUNT: usize = 4096;
const UNIT_BUCKET_MAX: usize = UNIT_BUCKET_COUNT - 1;
const UNIT_BUCKET_SCALE: f32 = UNIT_BUCKET_MAX as f32;

#[inline(always)]
fn unit_bucket_index(v: f32) -> usize {
    ((v * UNIT_BUCKET_SCALE) as usize).min(UNIT_BUCKET_MAX)
}

/// Exact percentile selection for finite `f32` values in `[0.0, 1.0]` using a
/// precomputed 4096-bin monotonic histogram.
///
/// Only values falling into the `<= K` target buckets are collected and selected,
/// avoiding full-array `select_nth_unstable_by` passes while remaining bitwise
/// identical to full exact selection.
fn bucket_exact_percentiles_unit<const K: usize>(
    values: &[f32],
    counts: &[u32; UNIT_BUCKET_COUNT],
    ps: [f32; K],
) -> [f32; K] {
    let mut out = [0.0f32; K];
    let n = values.len();
    if n == 0 {
        return out;
    }
    let mut target_buckets = [0usize; K];
    let mut target_ranks = [0usize; K];
    let mut valid = [false; K];
    let mut unique_buckets = [0usize; K];
    let mut unique_count = 0usize;
    let mut bucket_to_slot = [u8::MAX; UNIT_BUCKET_COUNT];

    for j in 0..K {
        let p = ps[j];
        if p.is_nan() || p <= 0.0 || p > 100.0 {
            continue;
        }
        let rank = ((p / 100.0) * n as f32).ceil().max(1.0) as usize;
        let idx = (rank - 1).min(n - 1);
        let mut cum = 0usize;
        let mut chosen_b = UNIT_BUCKET_MAX;
        let mut chosen_rel = 0usize;
        for (b, &c) in counts.iter().enumerate() {
            let next = cum + c as usize;
            if next > idx {
                chosen_b = b;
                chosen_rel = idx - cum;
                break;
            }
            cum = next;
        }
        valid[j] = true;
        target_buckets[j] = chosen_b;
        target_ranks[j] = chosen_rel;
        if bucket_to_slot[chosen_b] == u8::MAX {
            bucket_to_slot[chosen_b] = unique_count as u8;
            unique_buckets[unique_count] = chosen_b;
            unique_count += 1;
        }
    }

    if unique_count == 0 {
        return out;
    }

    let mut bins: Vec<Vec<f32>> = (0..unique_count)
        .map(|s| Vec::with_capacity(counts[unique_buckets[s]] as usize))
        .collect();

    if unique_count == 1 {
        crate::simd::collect_unit_bucket_single(values, unique_buckets[0], &mut bins[0]);
    } else {
        crate::simd::collect_unit_bucket_multi(values, &bucket_to_slot, &mut bins);
    }

    for j in 0..K {
        if !valid[j] {
            continue;
        }
        let slot = bucket_to_slot[target_buckets[j]] as usize;
        let bin = &mut bins[slot];
        if !bin.is_empty() {
            let rel = target_ranks[j].min(bin.len() - 1);
            out[j] = *bin
                .select_nth_unstable_by(rel, |a, b| a.to_bits().cmp(&b.to_bits()))
                .1;
        }
    }
    out
}

const INV_U8: [f32; 256] = {
    let mut table = [0.0f32; 256];
    let mut i = 1usize;
    while i < 256 {
        table[i] = 1.0 / (i as f32);
        i += 1;
    }
    table
};

#[inline(always)]
fn rgb_to_hsv_u8(r: u8, g: u8, b: u8) -> (f32, f32, f32, u8) {
    let max_u = r.max(g).max(b);
    let min_u = r.min(g).min(b);
    let chroma_u = max_u - min_u;
    let v = f32::from(max_u) * (1.0 / 255.0);
    let s = if max_u == 0 {
        0.0
    } else {
        f32::from(chroma_u) * INV_U8[max_u as usize]
    };
    if chroma_u == 0 {
        return (0.0, s, v, min_u);
    }
    let inv_c = INV_U8[chroma_u as usize];
    let hue = if max_u == r {
        let mut h = (i32::from(g) - i32::from(b)) as f32 * inv_c;
        if h < 0.0 {
            h += 6.0;
        }
        60.0 * h
    } else if max_u == g {
        60.0 * ((i32::from(b) - i32::from(r)) as f32 * inv_c + 2.0)
    } else {
        60.0 * ((i32::from(r) - i32::from(g)) as f32 * inv_c + 4.0)
    };
    (hue, s, v, min_u)
}

fn chroma_hist_index(value: f32, lo: f32, width: f32, bins: usize) -> usize {
    let idx = ((value - lo) / width).floor() as i64;
    idx.clamp(0, bins as i64 - 1) as usize
}

fn histogram_median(buckets: &[u64], count: u64, lo: f32, width: f32) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let rank = count.div_ceil(2);
    let mut cumulative = 0u64;
    for (idx, bucket) in buckets.iter().enumerate() {
        cumulative += bucket;
        if cumulative >= rank {
            return lo + (idx as f32 + 0.5) * width;
        }
    }
    lo + buckets.len() as f32 * width
}

/// 对 RGBA8 像素（行优先、每像素 4 字节）算 `ImageStats`。
pub fn image_stats_rgba8(pixels: &[u8], width: u32, height: u32) -> ImageStats {
    image_stats_rgba8_with_params(pixels, width, height, &WbAnchorParams::default())
}

/// `image_stats_rgba8` 的标定入口：锚点信号带与 Planck 门由参数传入。
pub fn image_stats_rgba8_with_params(
    pixels: &[u8],
    width: u32,
    height: u32,
    wb: &WbAnchorParams,
) -> ImageStats {
    let mut stats = ImageStats::zero(width, height);
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return stats;
    }
    let decode = srgb_decode_table();
    let log_lin = log_lin_table();
    let cap = (pixels.len() / 4).min(w.saturating_mul(h));
    let mut luma_buckets = [0u64; 256];
    let mut channel_buckets = [[0u64; 256]; 3];
    let mut dark_buckets = [0u64; 256];
    #[derive(Default)]
    struct ImageStatsScratch {
        linear_luma: Vec<f32>,
        saturations: Vec<f32>,
        luma_grid: Vec<f32>,
        wb_anchors: Vec<(f32, f32)>,
        sat_buf: Vec<f64>,
    }
    thread_local! {
        static IMAGE_STATS_SCRATCH: std::cell::RefCell<ImageStatsScratch> =
            std::cell::RefCell::new(ImageStatsScratch::default());
    }
    struct ImageStatsScratchGuard(ImageStatsScratch);
    impl Drop for ImageStatsScratchGuard {
        fn drop(&mut self) {
            let mut s = std::mem::take(&mut self.0);
            if s.linear_luma.capacity() <= 8 * 1024 * 1024
                && s.luma_grid.capacity() <= 8 * 1024 * 1024
                && s.sat_buf.capacity() <= 8 * 1024 * 1024
            {
                s.wb_anchors.clear();
                IMAGE_STATS_SCRATCH.with(|c| *c.borrow_mut() = s);
            }
        }
    }
    let mut scratch_guard =
        ImageStatsScratchGuard(IMAGE_STATS_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut())));
    let scratch = &mut scratch_guard.0;
    let total_pixels = w * h;
    let scan_pixels = (pixels.len() / 4).min(cap);
    if scratch.linear_luma.len() < scan_pixels {
        scratch.linear_luma.resize(scan_pixels, 0.0);
    }
    if scratch.saturations.len() < scan_pixels {
        scratch.saturations.resize(scan_pixels, 0.0);
    }
    scratch.wb_anchors.clear();
    let linear_luma = &mut scratch.linear_luma[..scan_pixels];
    let saturations = &mut scratch.saturations[..scan_pixels];
    let wb_anchors = &mut scratch.wb_anchors;
    let inv_255 = 1.0f32 / 255.0;
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;

    // Build display luma grid once for both micro_contrast and hf_ratio.
    let need_luma_grid = w >= 3 && h >= 3;
    if need_luma_grid && scratch.luma_grid.len() < total_pixels {
        scratch.luma_grid.resize(total_pixels, 0.0);
    }
    let luma_grid = if need_luma_grid {
        let g = &mut scratch.luma_grid[..total_pixels];
        if scan_pixels < total_pixels {
            g[scan_pixels..].fill(0.0);
        }
        g
    } else {
        &mut scratch.luma_grid[..0]
    };

    struct ScanChunk {
        count: usize,
        luma_buckets: [u64; 256],
        channel_buckets: [[u64; 256]; 3],
        dark_buckets: [u64; 256],
        lin_hist: Box<[u32; UNIT_BUCKET_COUNT]>,
        sat_hist: Box<[u32; UNIT_BUCKET_COUNT]>,
        sat_sum: f64,
        hue_weighted: [f32; 36],
        hue_weight_total: f32,
        skin_count: u64,
        dark_sum: u64,
        wb_band_count: usize,
        wb_anchor_count: usize,
        wb_hist_u: [u64; WB_CHROMA_HIST_BINS],
        wb_hist_v: [u64; WB_CHROMA_HIST_BINS],
        wb_anchors: Vec<(f32, f32)>,
    }

    let scan_slice = |px_bytes: &[u8],
                      luma_out: Option<&mut [f32]>,
                      lin_out: &mut [f32],
                      sat_out: &mut [f32]|
     -> ScanChunk {
        let mut luma_b = [0u64; 256];
        let mut ch_b = [[0u64; 256]; 3];
        let mut dark_b = [0u64; 256];
        let mut lin_hist = Box::new([0u32; UNIT_BUCKET_COUNT]);
        let mut sat_hist = Box::new([0u32; UNIT_BUCKET_COUNT]);
        let mut sat_sum = 0.0f64;
        let mut hue_weighted = [0.0f32; 36];
        let mut hue_weight_total = 0.0f32;
        let mut skin_count = 0u64;
        let mut dark_sum = 0u64;
        let mut wb_band_count = 0usize;
        let mut wb_anchor_count = 0usize;
        let mut wb_hist_u = [0u64; WB_CHROMA_HIST_BINS];
        let mut wb_hist_v = [0u64; WB_CHROMA_HIST_BINS];
        let mut anchors = Vec::new();
        let mut written = 0usize;

        let mut luma_opt = luma_out;
        let n_px = px_bytes.len() / 4;
        let mut i = 0usize;
        while i + 8 <= n_px {
            let px32: &[u8; 32] = px_bytes[i * 4..i * 4 + 32].try_into().unwrap();
            let lg_chunk: Option<&mut [f32; 8]> = match luma_opt {
                Some(ref mut lg_slice) if i + 8 <= lg_slice.len() => {
                    Some((&mut lg_slice[i..i + 8]).try_into().unwrap())
                }
                _ => None,
            };
            let lin_chunk: &mut [f32; 8] = (&mut lin_out[written..written + 8]).try_into().unwrap();
            let sat_chunk: &mut [f32; 8] = (&mut sat_out[written..written + 8]).try_into().unwrap();
            if let Some(batch) = crate::simd::stats_scan_batch8(
                px32,
                decode,
                &INV_U8,
                wb.luma_band.0,
                wb.luma_band.1,
                WB_ANCHOR_LOG_FLOOR,
                lg_chunk,
                lin_chunk,
                sat_chunk,
            ) {
                for k in 0..8 {
                    let r = px32[k * 4];
                    let g = px32[k * 4 + 1];
                    let b = px32[k * 4 + 2];
                    luma_b[batch.luma_bytes[k] as usize] += 1;
                    ch_b[0][r as usize] += 1;
                    ch_b[1][g as usize] += 1;
                    ch_b[2][b as usize] += 1;
                    lin_hist[batch.lin_bins[k] as usize] += 1;
                    sat_hist[batch.sat_bins[k] as usize] += 1;
                    let w_hue = batch.hue_weights[k];
                    hue_weighted[batch.hue_bins[k] as usize] += w_hue;
                    hue_weight_total += w_hue;
                    dark_b[batch.dark_bytes[k] as usize] += 1;
                }
                sat_sum += batch.sat_sum;
                skin_count += u64::from(batch.skin_count);
                wb_band_count += batch.wb_band_mask.count_ones() as usize;
                let mut cand = batch.wb_anchor_cand_mask;
                while cand != 0 {
                    let k = cand.trailing_zeros() as usize;
                    cand &= cand - 1;
                    let r = px32[k * 4];
                    let g = px32[k * 4 + 1];
                    let b = px32[k * 4 + 2];
                    let u = (log_lin[r as usize] - log_lin[g as usize]) as f32;
                    let v = (log_lin[b as usize] - log_lin[g as usize]) as f32;
                    if (u + v).abs() * inv_sqrt2 < wb.planck_delta {
                        wb_anchor_count += 1;
                        anchors.push((u, v));
                        wb_hist_u[chroma_hist_index(
                            u,
                            WB_CHROMA_HIST_LO,
                            WB_CHROMA_HIST_WIDTH,
                            WB_CHROMA_HIST_BINS,
                        )] += 1;
                        wb_hist_v[chroma_hist_index(
                            v,
                            WB_CHROMA_HIST_LO,
                            WB_CHROMA_HIST_WIDTH,
                            WB_CHROMA_HIST_BINS,
                        )] += 1;
                    }
                }
                written += 8;
                i += 8;
                continue;
            }
            for k in 0..8 {
                let idx = i + k;
                let base = idx * 4;
                let (r, g, b, a) = (
                    px_bytes[base],
                    px_bytes[base + 1],
                    px_bytes[base + 2],
                    px_bytes[base + 3],
                );
                if a == 0 {
                    if let Some(ref mut lg_slice) = luma_opt {
                        if idx < lg_slice.len() {
                            lg_slice[idx] = 0.0;
                        }
                    }
                    continue;
                }
                let luma_byte = display_luma_byte(r, g, b);
                luma_b[luma_byte as usize] += 1;
                ch_b[0][r as usize] += 1;
                ch_b[1][g as usize] += 1;
                ch_b[2][b as usize] += 1;
                if let Some(ref mut lg_slice) = luma_opt {
                    if idx < lg_slice.len() {
                        let rf = f32::from(r) * inv_255;
                        let gf = f32::from(g) * inv_255;
                        let bf = f32::from(b) * inv_255;
                        lg_slice[idx] = display_luma_f32(rf, gf, bf);
                    }
                }
                let lr = decode[r as usize];
                let lg = decode[g as usize];
                let lb = decode[b as usize];
                let lin_luma = 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
                lin_out[written] = lin_luma;
                lin_hist[unit_bucket_index(lin_luma)] += 1;
                if (wb.luma_band.0..=wb.luma_band.1).contains(&lin_luma)
                    && lr <= 0.75
                    && lg <= 0.75
                    && lb <= 0.75
                {
                    wb_band_count += 1;
                    if lr >= WB_ANCHOR_LOG_FLOOR
                        && lg >= WB_ANCHOR_LOG_FLOOR
                        && lb >= WB_ANCHOR_LOG_FLOOR
                    {
                        let u = (log_lin[r as usize] - log_lin[g as usize]) as f32;
                        let v = (log_lin[b as usize] - log_lin[g as usize]) as f32;
                        if (u + v).abs() * inv_sqrt2 < wb.planck_delta {
                            wb_anchor_count += 1;
                            anchors.push((u, v));
                            wb_hist_u[chroma_hist_index(
                                u,
                                WB_CHROMA_HIST_LO,
                                WB_CHROMA_HIST_WIDTH,
                                WB_CHROMA_HIST_BINS,
                            )] += 1;
                            wb_hist_v[chroma_hist_index(
                                v,
                                WB_CHROMA_HIST_LO,
                                WB_CHROMA_HIST_WIDTH,
                                WB_CHROMA_HIST_BINS,
                            )] += 1;
                        }
                    }
                }
                let (hue, s, v, dark_byte) = rgb_to_hsv_u8(r, g, b);
                sat_out[written] = s;
                sat_hist[unit_bucket_index(s)] += 1;
                written += 1;
                sat_sum += f64::from(s);
                let weight = s * v;
                let hue_bin = ((hue * 0.1) as usize).min(35);
                hue_weighted[hue_bin] += weight;
                hue_weight_total += weight;
                if (8.0..=50.0).contains(&hue)
                    && (0.15..=0.75).contains(&s)
                    && (0.15..=0.95).contains(&v)
                {
                    skin_count += 1;
                }
                dark_b[dark_byte as usize] += 1;
            }
            i += 8;
        }
        while i < n_px {
            let base = i * 4;
            let (r, g, b, a) = (
                px_bytes[base],
                px_bytes[base + 1],
                px_bytes[base + 2],
                px_bytes[base + 3],
            );
            if a == 0 {
                if let Some(ref mut lg_slice) = luma_opt {
                    if i < lg_slice.len() {
                        lg_slice[i] = 0.0;
                    }
                }
                i += 1;
                continue;
            }
            let luma_byte = display_luma_byte(r, g, b);
            luma_b[luma_byte as usize] += 1;
            ch_b[0][r as usize] += 1;
            ch_b[1][g as usize] += 1;
            ch_b[2][b as usize] += 1;
            if let Some(ref mut lg_slice) = luma_opt {
                if i < lg_slice.len() {
                    let rf = f32::from(r) * inv_255;
                    let gf = f32::from(g) * inv_255;
                    let bf = f32::from(b) * inv_255;
                    lg_slice[i] = display_luma_f32(rf, gf, bf);
                }
            }
            let lr = decode[r as usize];
            let lg = decode[g as usize];
            let lb = decode[b as usize];
            let lin_luma = 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
            lin_out[written] = lin_luma;
            lin_hist[unit_bucket_index(lin_luma)] += 1;
            if (wb.luma_band.0..=wb.luma_band.1).contains(&lin_luma)
                && lr <= 0.75
                && lg <= 0.75
                && lb <= 0.75
            {
                wb_band_count += 1;
                if lr >= WB_ANCHOR_LOG_FLOOR
                    && lg >= WB_ANCHOR_LOG_FLOOR
                    && lb >= WB_ANCHOR_LOG_FLOOR
                {
                    let u = (log_lin[r as usize] - log_lin[g as usize]) as f32;
                    let v = (log_lin[b as usize] - log_lin[g as usize]) as f32;
                    if (u + v).abs() * inv_sqrt2 < wb.planck_delta {
                        wb_anchor_count += 1;
                        anchors.push((u, v));
                        wb_hist_u[chroma_hist_index(
                            u,
                            WB_CHROMA_HIST_LO,
                            WB_CHROMA_HIST_WIDTH,
                            WB_CHROMA_HIST_BINS,
                        )] += 1;
                        wb_hist_v[chroma_hist_index(
                            v,
                            WB_CHROMA_HIST_LO,
                            WB_CHROMA_HIST_WIDTH,
                            WB_CHROMA_HIST_BINS,
                        )] += 1;
                    }
                }
            }
            let (hue, s, v, dark_byte) = rgb_to_hsv_u8(r, g, b);
            sat_out[written] = s;
            sat_hist[unit_bucket_index(s)] += 1;
            written += 1;
            sat_sum += f64::from(s);
            let weight = s * v;
            let hue_bin = ((hue * 0.1) as usize).min(35);
            hue_weighted[hue_bin] += weight;
            hue_weight_total += weight;
            if (8.0..=50.0).contains(&hue)
                && (0.15..=0.75).contains(&s)
                && (0.15..=0.95).contains(&v)
            {
                skin_count += 1;
            }
            dark_b[dark_byte as usize] += 1;
            i += 1;
        }
        for (d, &c) in dark_b.iter().enumerate() {
            dark_sum += c * (d as u64);
        }

        ScanChunk {
            count: written,
            luma_buckets: luma_b,
            channel_buckets: ch_b,
            dark_buckets: dark_b,
            lin_hist,
            sat_hist,
            sat_sum,
            hue_weighted,
            hue_weight_total,
            skin_count,
            dark_sum,
            wb_band_count,
            wb_anchor_count,
            wb_hist_u,
            wb_hist_v,
            wb_anchors: anchors,
        }
    };

    let mut sat_sum = 0.0f64;
    let mut hue_weighted = [0.0f32; 36];
    let mut hue_weight_total = 0.0f32;
    let mut skin_count = 0u64;
    let mut dark_sum = 0u64;
    let mut wb_band_count = 0usize;
    let mut wb_anchor_count = 0usize;
    let mut wb_hist_u = [0u64; WB_CHROMA_HIST_BINS];
    let mut wb_hist_v = [0u64; WB_CHROMA_HIST_BINS];
    let mut lin_hist = Box::new([0u32; UNIT_BUCKET_COUNT]);
    let mut sat_hist = Box::new([0u32; UNIT_BUCKET_COUNT]);
    #[allow(unused_mut, unused_assignments)]
    let mut count = 0usize;
    #[allow(unused_mut, unused_assignments)]
    let mut did_par_scan = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1
            && scan_pixels >= crate::rows::PARALLEL_MIN_PIXELS
            && scan_pixels == total_pixels
        {
            let mid = scan_pixels / 2;
            let (px0, px1) = pixels[..scan_pixels * 4].split_at(mid * 4);
            let (lin0, lin1) = linear_luma.split_at_mut(mid);
            let (sat0, sat1) = saturations.split_at_mut(mid);
            let (lg0, lg1) = if need_luma_grid {
                let (a, b) = luma_grid.split_at_mut(mid);
                (Some(a), Some(b))
            } else {
                (None, None)
            };
            let (c0, c1) = std::thread::scope(|scope| {
                let h1 = scope.spawn(|| scan_slice(px1, lg1, lin1, sat1));
                let c0 = scan_slice(px0, lg0, lin0, sat0);
                let c1 = h1.join().expect("stats scan worker panicked");
                (c0, c1)
            });
            if c0.count < mid {
                linear_luma.copy_within(mid..mid + c1.count, c0.count);
                saturations.copy_within(mid..mid + c1.count, c0.count);
            }
            count = c0.count + c1.count;
            for i in 0..256 {
                luma_buckets[i] = c0.luma_buckets[i] + c1.luma_buckets[i];
                dark_buckets[i] = c0.dark_buckets[i] + c1.dark_buckets[i];
                for ((dst, a), b) in channel_buckets
                    .iter_mut()
                    .zip(c0.channel_buckets.iter())
                    .zip(c1.channel_buckets.iter())
                {
                    dst[i] = a[i] + b[i];
                }
            }
            for i in 0..UNIT_BUCKET_COUNT {
                lin_hist[i] = c0.lin_hist[i] + c1.lin_hist[i];
                sat_hist[i] = c0.sat_hist[i] + c1.sat_hist[i];
            }
            sat_sum = c0.sat_sum + c1.sat_sum;
            for ((dst, a), b) in hue_weighted
                .iter_mut()
                .zip(c0.hue_weighted.iter())
                .zip(c1.hue_weighted.iter())
            {
                *dst = *a + *b;
            }
            hue_weight_total = c0.hue_weight_total + c1.hue_weight_total;
            skin_count = c0.skin_count + c1.skin_count;
            dark_sum = c0.dark_sum + c1.dark_sum;
            wb_band_count = c0.wb_band_count + c1.wb_band_count;
            wb_anchor_count = c0.wb_anchor_count + c1.wb_anchor_count;
            for i in 0..WB_CHROMA_HIST_BINS {
                wb_hist_u[i] = c0.wb_hist_u[i] + c1.wb_hist_u[i];
                wb_hist_v[i] = c0.wb_hist_v[i] + c1.wb_hist_v[i];
            }
            wb_anchors.extend_from_slice(&c0.wb_anchors);
            wb_anchors.extend_from_slice(&c1.wb_anchors);
            did_par_scan = true;
        }
    }

    let count = if did_par_scan {
        count
    } else {
        let lg_opt = if need_luma_grid {
            Some(&mut *luma_grid)
        } else {
            None
        };
        let c = scan_slice(&pixels[..scan_pixels * 4], lg_opt, linear_luma, saturations);
        luma_buckets = c.luma_buckets;
        channel_buckets = c.channel_buckets;
        dark_buckets = c.dark_buckets;
        lin_hist = c.lin_hist;
        sat_hist = c.sat_hist;
        sat_sum = c.sat_sum;
        hue_weighted = c.hue_weighted;
        hue_weight_total = c.hue_weight_total;
        skin_count = c.skin_count;
        dark_sum = c.dark_sum;
        wb_band_count = c.wb_band_count;
        wb_anchor_count = c.wb_anchor_count;
        wb_hist_u = c.wb_hist_u;
        wb_hist_v = c.wb_hist_v;
        wb_anchors.extend_from_slice(&c.wb_anchors);
        c.count
    };

    if count == 0 {
        return stats;
    }
    stats.count = count;
    let n = count as u64;
    let nf = count as f32;
    stats.luma_p01 = bucket_percentile(&luma_buckets, n, 0.1);
    stats.luma_p1 = bucket_percentile(&luma_buckets, n, 1.0);
    stats.luma_p5 = bucket_percentile(&luma_buckets, n, 5.0);
    stats.luma_p25 = bucket_percentile(&luma_buckets, n, 25.0);
    stats.luma_p50 = bucket_percentile(&luma_buckets, n, 50.0);
    stats.luma_p75 = bucket_percentile(&luma_buckets, n, 75.0);
    stats.luma_p95 = bucket_percentile(&luma_buckets, n, 95.0);
    stats.luma_p99 = bucket_percentile(&luma_buckets, n, 99.0);
    stats.luma_p999 = bucket_percentile(&luma_buckets, n, 99.9);
    stats.clip_low_ratio = (luma_buckets[0] + luma_buckets[1] + luma_buckets[2]) as f32 / nf;
    stats.clip_high_ratio = (luma_buckets[253] + luma_buckets[254] + luma_buckets[255]) as f32 / nf;
    for (clip, buckets) in stats
        .channel_clip_high
        .iter_mut()
        .zip(channel_buckets.iter())
    {
        *clip = (buckets[253] + buckets[254] + buckets[255]) as f32 / nf;
    }
    let sat_buf = &mut scratch.sat_buf;
    let lin_hist_ref: &[u32; UNIT_BUCKET_COUNT] = &lin_hist;
    let sat_hist_ref: &[u32; UNIT_BUCKET_COUNT] = &sat_hist;
    let ([p01, p02, p5, p25, p50, p95, p99, p995, p998], sat_p90, micro_c, hf_r) = {
        #[allow(unused_mut, unused_assignments)]
        let mut par_res = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && total_pixels >= crate::rows::PARALLEL_MIN_PIXELS && need_luma_grid {
                let luma_slice: &[f32] = &*luma_grid;
                let lin_active = &linear_luma[..count];
                let sat_active = &saturations[..count];
                par_res = Some(std::thread::scope(|scope| {
                    let sat_ref = &mut *sat_buf;
                    let h_hf =
                        scope.spawn(move || hf_ratio_from_luma_into(luma_slice, w, h, sat_ref));
                    let lin_p = bucket_exact_percentiles_unit(
                        lin_active,
                        lin_hist_ref,
                        [0.1, 0.2, 5.0, 25.0, 50.0, 95.0, 99.0, 99.5, 99.8],
                    );
                    let [sp90] = bucket_exact_percentiles_unit(sat_active, sat_hist_ref, [90.0]);
                    let mc = micro_contrast_from_luma(luma_slice, w, h);
                    let hf = h_hf.join().expect("stats spatial worker panicked");
                    (lin_p, sp90, mc, hf)
                }));
            }
        }
        match par_res {
            Some(r) => r,
            None => {
                let lin_p = bucket_exact_percentiles_unit(
                    &linear_luma[..count],
                    lin_hist_ref,
                    [0.1, 0.2, 5.0, 25.0, 50.0, 95.0, 99.0, 99.5, 99.8],
                );
                let [sp90] =
                    bucket_exact_percentiles_unit(&saturations[..count], sat_hist_ref, [90.0]);
                let (mc, hf) = if need_luma_grid {
                    (
                        micro_contrast_from_luma(luma_grid, w, h),
                        hf_ratio_from_luma_into(luma_grid, w, h, sat_buf),
                    )
                } else {
                    (0.0, 0.0)
                };
                (lin_p, sp90, mc, hf)
            }
        }
    };
    stats.linear_p01 = p01;
    stats.linear_p02 = p02;
    stats.linear_p5 = p5;
    stats.linear_p25 = p25;
    stats.linear_p50 = p50;
    stats.linear_p95 = p95;
    stats.linear_p99 = p99;
    stats.linear_p995 = p995;
    stats.linear_p998 = p998;
    stats.mean_saturation = (sat_sum / count as f64) as f32;
    stats.saturation_p90 = sat_p90;
    if hue_weight_total > 0.0 {
        let inv_hue = 1.0 / hue_weight_total;
        for (hist, weight) in stats.hue_histogram.iter_mut().zip(hue_weighted.iter()) {
            *hist = *weight * inv_hue;
        }
    }
    stats.skin_proxy_ratio = skin_count as f32 / nf;
    stats.dark_mean = (dark_sum as f64 / (count as f64 * 255.0)) as f32;
    stats.dark_p10 = bucket_percentile(&dark_buckets, n, 10.0) as f32 * inv_255;
    stats.wb_anchor_count = wb_anchor_count;
    stats.wb_anchor_band_count = wb_band_count;
    stats.wb_anchor_luma_band = wb.luma_band;
    if wb_band_count > 0 {
        stats.wb_anchor_inlier_ratio = wb_anchor_count as f32 / wb_band_count as f32;
    }
    if wb_anchor_count > 0 {
        let count = wb_anchor_count as u64;
        let median_u = histogram_median(&wb_hist_u, count, WB_CHROMA_HIST_LO, WB_CHROMA_HIST_WIDTH);
        let median_v = histogram_median(&wb_hist_v, count, WB_CHROMA_HIST_LO, WB_CHROMA_HIST_WIDTH);
        stats.wb_anchor_chroma_median = [median_u, median_v];
        let mut spread_hist = [0u64; WB_SPREAD_HIST_BINS];
        for &(u, v) in wb_anchors.iter() {
            let d = (u - median_u).abs().max((v - median_v).abs());
            spread_hist[chroma_hist_index(d, 0.0, WB_CHROMA_HIST_WIDTH, WB_SPREAD_HIST_BINS)] += 1;
        }
        stats.wb_anchor_chroma_spread =
            histogram_median(&spread_hist, count, 0.0, WB_CHROMA_HIST_WIDTH);
    }
    if need_luma_grid {
        stats.micro_contrast = micro_c;
        stats.hf_ratio = hf_r;
    }
    stats
}

fn micro_contrast_from_luma(luma_grid: &[f32], width: usize, height: usize) -> f32 {
    if width < 3 || height < 3 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for y in 1..height - 1 {
        let row_prev = &luma_grid[(y - 1) * width..y * width];
        let row_curr = &luma_grid[y * width..(y + 1) * width];
        let row_next = &luma_grid[(y + 1) * width..(y + 2) * width];
        sum += crate::simd::micro_contrast_row_sum(row_prev, row_curr, row_next);
    }
    let count = (width - 2) * (height - 2);
    (sum / count as f64) as f32
}

fn hf_ratio_from_luma_into(
    luma_grid: &[f32],
    width: usize,
    height: usize,
    sat: &mut Vec<f64>,
) -> f32 {
    if width < 9 || height < 9 {
        return 0.0;
    }
    // 2D prefix sum (integral image) in f64: O(W*H) build, O(1) box mean for radius 1 & 4.
    let stride = width + 1;
    let sat_len = (height + 1) * stride;
    if sat.len() < sat_len {
        sat.resize(sat_len, 0.0);
    }
    let sat_active = &mut sat[..sat_len];
    sat_active[..stride].fill(0.0);
    for y in 0..height {
        let src_row = &luma_grid[y * width..(y + 1) * width];
        let curr_off = (y + 1) * stride;
        let (prev_part, curr_part) = sat_active.split_at_mut(curr_off);
        let prev_row = &prev_part[y * stride + 1..y * stride + 1 + width];
        curr_part[0] = 0.0;
        let curr_row = &mut curr_part[1..1 + width];
        crate::simd::sat_accum_row_f32_to_f64(src_row, prev_row, curr_row);
    }
    let mut e1 = 0.0f64;
    let mut e4 = 0.0f64;
    for y in 4..height - 4 {
        let r1_top = &sat_active[(y - 1) * stride..(y - 1) * stride + stride];
        let r1_bot = &sat_active[(y + 2) * stride..(y + 2) * stride + stride];
        let r4_top = &sat_active[(y - 4) * stride..(y - 4) * stride + stride];
        let r4_bot = &sat_active[(y + 5) * stride..(y + 5) * stride + stride];
        let luma_row = &luma_grid[y * width..(y + 1) * width];
        let (re1, re4) =
            crate::simd::hf_ratio_row_energies(luma_row, r1_top, r1_bot, r4_top, r4_bot);
        e1 += re1;
        e4 += re4;
    }
    if e4 <= 0.0 {
        0.0
    } else {
        (e1 / e4) as f32
    }
}

/// 噪声 σ̂（期 4 D3，Q2-d 改版；底稿 demosaic 后 MAD 法废止）。
pub fn noise_sigma_rgba8(pixels: &[u8], width: u32, height: u32, kappa: f32) -> Option<f32> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let horiz_count = h * w.saturating_sub(6);
    let vert_count = w * h.saturating_sub(6);
    let cap = horiz_count + vert_count;
    if cap < 100 {
        return None;
    }
    let n = w * h;

    #[derive(Default)]
    struct NoiseSigmaScratch {
        luma: Vec<f32>,
        anscombe: Vec<f32>,
        diffs: Vec<f32>,
        slope_sums: Vec<f32>,
    }
    thread_local! {
        static NOISE_SIGMA_SCRATCH: std::cell::RefCell<NoiseSigmaScratch> =
            std::cell::RefCell::new(NoiseSigmaScratch::default());
    }
    struct NoiseSigmaScratchGuard(NoiseSigmaScratch);
    impl Drop for NoiseSigmaScratchGuard {
        fn drop(&mut self) {
            let s = std::mem::take(&mut self.0);
            if s.diffs.capacity() <= 8 * 1024 * 1024 && s.luma.capacity() <= 8 * 1024 * 1024 {
                NOISE_SIGMA_SCRATCH.with(|c| *c.borrow_mut() = s);
            }
        }
    }
    let mut scratch_guard =
        NoiseSigmaScratchGuard(NOISE_SIGMA_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut())));
    let s = &mut scratch_guard.0;
    if s.luma.len() < n {
        s.luma.resize(n, 0.0);
    }
    if s.anscombe.len() < n {
        s.anscombe.resize(n, 0.0);
    }
    if s.diffs.len() < cap {
        s.diffs.resize(cap, 0.0);
    }
    if s.slope_sums.len() < cap {
        s.slope_sums.resize(cap, 0.0);
    }

    let avail = (pixels.len() / 4).min(n);
    #[allow(unused_mut, unused_assignments)]
    let mut ns_workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if n >= crate::rows::PARALLEL_MIN_PIXELS {
        ns_workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }

    if ns_workers > 1 && avail > 0 {
        let chunk = avail.div_ceil(ns_workers);
        let px_avail = &pixels[..avail * 4];
        std::thread::scope(|scope| {
            for ((pc, lc), ac) in px_avail
                .chunks(chunk * 4)
                .zip(s.luma[..avail].chunks_mut(chunk))
                .zip(s.anscombe[..avail].chunks_mut(chunk))
            {
                scope.spawn(move || crate::simd::noise_sigma_extract_row(pc, lc, ac));
            }
        });
    } else {
        crate::simd::noise_sigma_extract_row(
            &pixels[..avail * 4],
            &mut s.luma[..avail],
            &mut s.anscombe[..avail],
        );
    }
    if avail < n {
        let zero_ans = 2.0 * 0.375f32.sqrt();
        s.luma[avail..n].fill(0.0);
        s.anscombe[avail..n].fill(zero_ans);
    }

    let luma: &[f32] = &s.luma[..n];
    let anscombe: &[f32] = &s.anscombe[..n];
    let (h_diffs, v_diffs) = s.diffs[..cap].split_at_mut(horiz_count);
    let (h_slopes, v_slopes) = s.slope_sums[..cap].split_at_mut(horiz_count);

    let run_horiz = |hd: &mut [f32], hs: &mut [f32]| {
        if w >= 7 {
            let row_out = w - 6;
            for y in 0..h {
                let l_row = &luma[y * w..(y + 1) * w];
                let a_row = &anscombe[y * w..(y + 1) * w];
                let off = y * row_out;
                crate::simd::noise_sigma_diffs_slopes_row(
                    &a_row[..row_out],
                    &a_row[3..3 + row_out],
                    &a_row[6..6 + row_out],
                    &l_row[..row_out],
                    &l_row[3..3 + row_out],
                    &l_row[6..6 + row_out],
                    &mut hd[off..off + row_out],
                    &mut hs[off..off + row_out],
                );
            }
        }
    };
    let run_vert = |vd: &mut [f32], vs: &mut [f32]| {
        if h >= 7 {
            for y in 0..h - 6 {
                let l0 = &luma[y * w..(y + 1) * w];
                let l1 = &luma[(y + 3) * w..(y + 4) * w];
                let l2 = &luma[(y + 6) * w..(y + 7) * w];
                let a0 = &anscombe[y * w..(y + 1) * w];
                let a1 = &anscombe[(y + 3) * w..(y + 4) * w];
                let a2 = &anscombe[(y + 6) * w..(y + 7) * w];
                let off = y * w;
                crate::simd::noise_sigma_diffs_slopes_row(
                    a0,
                    a1,
                    a2,
                    l0,
                    l1,
                    l2,
                    &mut vd[off..off + w],
                    &mut vs[off..off + w],
                );
            }
        }
    };

    if ns_workers > 1 && w >= 7 && h >= 7 {
        std::thread::scope(|scope| {
            let h_handle = scope.spawn(|| run_horiz(h_diffs, h_slopes));
            run_vert(v_diffs, v_slopes);
            h_handle.join().expect("noise_sigma horiz worker panicked");
        });
    } else {
        run_horiz(h_diffs, h_slopes);
        run_vert(v_diffs, v_slopes);
    }

    let diffs = &mut s.diffs[..cap];
    let slope_sums = &mut s.slope_sums[..cap];

    let (mad, slope_sum_median) = {
        #[allow(unused_mut, unused_assignments)]
        let mut par_res = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && n >= crate::rows::PARALLEL_MIN_PIXELS {
                par_res = Some(std::thread::scope(|scope| {
                    let ss_ref = &mut *slope_sums;
                    let h_slope = scope.spawn(move || percentile_nonneg_in_place(ss_ref, 50.0));
                    let median = percentile_in_place(diffs, 50.0);
                    crate::simd::abs_sub_scalar_in_place(diffs, median);
                    let mad = percentile_nonneg_in_place(diffs, 50.0);
                    let sm = h_slope.join().expect("noise_sigma slope worker panicked");
                    (mad, sm)
                }));
            }
        }
        match par_res {
            Some(r) => r,
            None => {
                let median = percentile_in_place(diffs, 50.0);
                crate::simd::abs_sub_scalar_in_place(diffs, median);
                let mad = percentile_nonneg_in_place(diffs, 50.0);
                if mad <= 0.0 {
                    return Some(0.0);
                }
                let sm = percentile_nonneg_in_place(slope_sums, 50.0);
                (mad, sm)
            }
        }
    };
    if mad <= 0.0 {
        return Some(0.0);
    }
    let inv_3 = 1.0f32 / 3.0;
    let slope_median = (slope_sum_median * inv_3 + 0.375).sqrt();
    let sigma_counts = kappa * 1.4826 * mad / 6.0f32.sqrt() * slope_median;
    Some(sigma_counts / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 已知分布像素阵：百分位与解析值逐一相等（变异：索引差一 ⇒ 红）。
    #[test]
    fn percentiles_exact_on_synthetic() {
        let mut pixels = Vec::new();
        for (value, count) in [(0u8, 10usize), (64, 40), (128, 30), (255, 20)] {
            for _ in 0..count {
                pixels.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let stats = image_stats_rgba8(&pixels, 100, 1);
        assert_eq!(stats.count, 100);
        assert_eq!(stats.luma_p01, 0);
        assert_eq!(stats.luma_p1, 0);
        assert_eq!(stats.luma_p5, 0);
        assert_eq!(stats.luma_p25, 64);
        assert_eq!(stats.luma_p50, 64);
        assert_eq!(stats.luma_p75, 128);
        assert_eq!(stats.luma_p95, 255);
        assert_eq!(stats.luma_p99, 255);
        assert_eq!(stats.luma_p999, 255);
        assert!((stats.clip_low_ratio - 0.10).abs() < 1e-6);
        assert!((stats.clip_high_ratio - 0.20).abs() < 1e-6);
    }

    /// 线性百分位：半黑半白图的线性中位应为 decode(0.5) 与 1 的
    #[test]
    fn linear_percentiles_half_black_half_white() {
        let mut pixels = Vec::new();
        for _ in 0..50 {
            pixels.extend_from_slice(&[0, 0, 0, 255]);
        }
        for _ in 0..50 {
            pixels.extend_from_slice(&[255, 255, 255, 255]);
        }
        let stats = image_stats_rgba8(&pixels, 100, 1);
        assert_eq!(stats.linear_p50, 0.0, "下分位 P50 落在黑半");
        assert_eq!(stats.linear_p99, 1.0, "P99 落在白半");
        assert_eq!(stats.linear_p995, 1.0, "P99.5 落在白半");
        assert_eq!(stats.linear_p02, 0.0, "P0.2 落在黑半");
        assert_eq!(stats.linear_p25, 0.0, "P25 落在黑半");
        assert_eq!(stats.linear_p998, 1.0, "P99.8 落在白半");
    }

    /// 暗通道 p10：灰阶分布 0×5、100×45、200×50 ⇒ p10 取第 10 个样本
    #[test]
    fn dark_p10_low_percentile_shape() {
        let mut pixels = Vec::new();
        for (value, count) in [(0u8, 5usize), (100, 45), (200, 50)] {
            for _ in 0..count {
                pixels.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let stats = image_stats_rgba8(&pixels, 100, 1);
        assert!(
            (stats.dark_p10 - 100.0 / 255.0).abs() < 1e-6,
            "dark_p10 应为 100/255，实得 {}",
            stats.dark_p10
        );
        assert!(
            (stats.dark_mean - 145.0 / 255.0).abs() < 1e-6,
            "dark_mean 应为 145/255，实得 {}",
            stats.dark_mean
        );
    }

    /// 注入 σ 已知的高斯噪声到平坦图：新估计（Anscombe + stride-3
    #[test]
    fn noise_sigma_recovers_injected() {
        let mut state: u64 = 0x9E3779B97F4A7C15;
        let mut next_gaussian = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let u1 = ((state >> 11) as f64 / (1u64 << 53) as f64).clamp(1e-12, 1.0);
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let u2 = (state >> 11) as f64 / (1u64 << 53) as f64;
            (libm::sqrt(-2.0 * libm::log(u1)) * libm::cos(2.0 * std::f64::consts::PI * u2)) as f32
        };
        for (base, sigma) in [(0.5f32, 0.03f32), (0.5, 0.01), (0.2, 0.03)] {
            let (w, h) = (256u32, 256u32);
            let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
            for pixel in pixels.chunks_exact_mut(4) {
                let value = (base * 255.0 + next_gaussian() * sigma * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                pixel[0] = value;
                pixel[1] = value;
                pixel[2] = value;
                pixel[3] = 255;
            }
            let estimate =
                noise_sigma_rgba8(&pixels, w, h, NOISE_KAPPA).expect("256² 平坦含噪图应能估出 σ");
            let error = (estimate - sigma).abs() / sigma;
            assert!(
                error <= 0.20,
                "基底 {base}、真值 σ {sigma} 时估计 {estimate} 误差 {error:.3} 超 ±20%"
            );
        }
    }

    /// 暗通道均值与 `estimate_atmospheric_light` 的 dark_mean 同定义：
    #[test]
    fn dark_mean_matches_atmospheric_light() {
        let mut pixels = Vec::new();
        for index in 0..64 {
            let v = (index * 4) as u8;
            pixels.extend_from_slice(&[v, 255 - v, 128, 255]);
        }
        let stats = image_stats_rgba8(&pixels, 8, 8);
        let (_, dark) =
            crate::filter::estimate_atmospheric_light(8, 8, &pixels).expect("8×8 图应能估大气光");
        assert!(
            (stats.dark_mean - dark).abs() < 1e-6,
            "dark_mean {} 与 estimate_atmospheric_light {} 不一致",
            stats.dark_mean,
            dark
        );
    }

    /// R1 `wb_anchor_is_per_pixel`（C1 阶段 1）：左半纯黑块 + 右半
    #[test]
    fn wb_anchor_is_per_pixel() {
        let mut pixels = Vec::new();
        for _ in 0..50 {
            pixels.extend_from_slice(&[0, 0, 0, 255]);
        }
        for index in 0..50 {
            let base = 80u8 + index as u8;
            pixels.extend_from_slice(&[base + 8, base, base - 8, 255]);
        }
        let stats = image_stats_rgba8(&pixels, 100, 1);
        assert_eq!(stats.wb_anchor_band_count, 50, "信号带内应只有右半 50 像素");
        assert_eq!(stats.wb_anchor_count, 50, "锚点集应只有右半 50 像素");
        assert!(
            (stats.wb_anchor_inlier_ratio - 1.0).abs() < 1e-6,
            "召回率应为 1.0，实得 {}",
            stats.wb_anchor_inlier_ratio
        );
        assert!(
            (stats.wb_anchor_chroma_median[0] - 0.156).abs() < 0.01,
            "锚点 u 中位应 ≈ 0.156（右半灰阶微暖，线性域），实得 {}",
            stats.wb_anchor_chroma_median[0]
        );
        assert!(
            (stats.wb_anchor_chroma_median[1] + 0.167).abs() < 0.01,
            "锚点 v 中位应 ≈ −0.167，实得 {}",
            stats.wb_anchor_chroma_median[1]
        );
    }

    /// R2 `wb_anchor_excludes_no_signal`（C1 阶段 1）：全图通道
    #[test]
    fn wb_anchor_excludes_no_signal() {
        let mut pixels = Vec::new();
        for _ in 0..100 {
            pixels.extend_from_slice(&[2, 2, 2, 255]);
        }
        let stats = image_stats_rgba8(&pixels, 100, 1);
        assert_eq!(stats.wb_anchor_band_count, 0, "近黑图信号带应为空");
        assert_eq!(stats.wb_anchor_count, 0, "近黑图锚点集应为空");
        assert_eq!(stats.wb_anchor_inlier_ratio, 0.0, "召回率应为 0");
        let mut sodium = Vec::new();
        for _ in 0..100 {
            sodium.extend_from_slice(&[200, 30, 0, 255]);
        }
        let sodium_stats = image_stats_rgba8(&sodium, 100, 1);
        assert_eq!(
            sodium_stats.wb_anchor_band_count, 100,
            "钠灯像素应在信号带内"
        );
        assert_eq!(
            sodium_stats.wb_anchor_count, 0,
            "B 通道为零的钠灯像素不许进锚点"
        );
        assert_eq!(sodium_stats.wb_anchor_inlier_ratio, 0.0);
    }

    /// R3 `wb_planck_prefilter_excludes_green`（C1 阶段 1）：绿林合成图
    #[test]
    fn wb_planck_prefilter_excludes_green() {
        let mut pixels = Vec::new();
        for _ in 0..50 {
            pixels.extend_from_slice(&[30, 120, 30, 255]);
        }
        for _ in 0..50 {
            pixels.extend_from_slice(&[128, 128, 128, 255]);
        }
        let stats = image_stats_rgba8(&pixels, 100, 1);
        assert_eq!(stats.wb_anchor_band_count, 100, "绿 + 灰皆应在信号带内");
        assert_eq!(stats.wb_anchor_count, 50, "锚点集应只有 50 灰像素");
        assert!(
            (stats.wb_anchor_inlier_ratio - 0.5).abs() < 1e-6,
            "召回率应为 0.5（绿像素被 Planck 门拦），实得 {}",
            stats.wb_anchor_inlier_ratio
        );
        assert!(
            stats.wb_anchor_chroma_median[0].abs() < 0.002
                && stats.wb_anchor_chroma_median[1].abs() < 0.002,
            "锚点色度中位应 ≈ (0, 0)，实得 {:?}",
            stats.wb_anchor_chroma_median
        );
    }

    /// R4 `wb_anchor_stats_streaming_exact`（C1 阶段 1）：已知分布小图，
    #[test]
    fn wb_anchor_stats_streaming_exact() {
        let mut pixels = Vec::new();
        for index in 0..200 {
            let base = 90u8 + (index % 50) as u8;
            let tint = index % 7 - 3;
            let r = (base as i32 + tint * 3).clamp(0, 255) as u8;
            let g = base;
            let b = (base as i32 - tint * 3).clamp(0, 255) as u8;
            pixels.extend_from_slice(&[r, g, b, 255]);
        }
        let stats = image_stats_rgba8(&pixels, 200, 1);
        assert_eq!(stats.wb_anchor_count, 200, "200 像素应全进锚点");
        let mut us: Vec<f32> = Vec::new();
        let mut vs: Vec<f32> = Vec::new();
        for pixel in pixels.chunks_exact(4) {
            let lin = [
                srgb_decode_extended(pixel[0] as f32 / 255.0),
                srgb_decode_extended(pixel[1] as f32 / 255.0),
                srgb_decode_extended(pixel[2] as f32 / 255.0),
            ];
            let lin_luma = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
            if !(WB_ANCHOR_LUMA_BAND.0..=WB_ANCHOR_LUMA_BAND.1).contains(&lin_luma) {
                continue;
            }
            let u = libm::log(f64::from(lin[0] / lin[1])) as f32;
            let v = libm::log(f64::from(lin[2] / lin[1])) as f32;
            if (u + v).abs() / std::f32::consts::SQRT_2 >= WB_ANCHOR_PLANCK_DELTA {
                continue;
            }
            us.push(u);
            vs.push(v);
        }
        assert_eq!(us.len(), 200, "暴力全量亦应得 200 锚点");
        us.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        vs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let brute_u = sorted_percentile(&us, 50.0);
        let brute_v = sorted_percentile(&vs, 50.0);
        assert!(
            (stats.wb_anchor_chroma_median[0] - brute_u).abs() <= 0.001,
            "流式 u 中位 {} 与暴力 {} 差超 0.001",
            stats.wb_anchor_chroma_median[0],
            brute_u
        );
        assert!(
            (stats.wb_anchor_chroma_median[1] - brute_v).abs() <= 0.001,
            "流式 v 中位 {} 与暴力 {} 差超 0.001",
            stats.wb_anchor_chroma_median[1],
            brute_v
        );
        let mut ds: Vec<f32> = us
            .iter()
            .zip(vs.iter())
            .map(|(u, v)| (u - brute_u).abs().max((v - brute_v).abs()))
            .collect();
        ds.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let brute_spread = sorted_percentile(&ds, 50.0);
        assert!(
            brute_spread > 0.0,
            "本分布散布应非零（否则散布断言恒绿），实得 {brute_spread}"
        );
        assert!(
            (stats.wb_anchor_chroma_spread - brute_spread).abs() <= 0.002,
            "流式散布 {} 与暴力 {} 差超 0.002",
            stats.wb_anchor_chroma_spread,
            brute_spread
        );
    }
}
