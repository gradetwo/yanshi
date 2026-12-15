#[allow(unused_imports)]
use super::*;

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
