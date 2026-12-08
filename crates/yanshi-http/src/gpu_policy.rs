//! **★ GPU 分流策略：小输入走 CPU，大输入才走 GPU ✗ ★**（第 281 轮 ✓；**用户第 593／594 轮 ✓**）。

/// **★ 阈值现在住在 `yanshi-gpu` ✗ ★**（第 304 轮 ✓）：
#[cfg(feature = "gpu")]
pub use yanshi_gpu::GPU_MIN_PIXELS;

#[cfg(feature = "gpu")]
pub use yanshi_gpu::should_use_gpu;

/// **∴ 没有 feature 时的**同一条口径**** ✓（**∴ 于是**判据在任何配置下都能跑 ✓）
#[cfg(not(feature = "gpu"))]
pub const GPU_MIN_PIXELS: usize = 30_000;

/// **∴ 没有 feature 时的**同一条口径**** ✓
#[cfg(not(feature = "gpu"))]
#[must_use]
pub const fn should_use_gpu(pixels: usize) -> bool {
    pixels >= GPU_MIN_PIXELS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_is_only_used_above_the_measured_break_even() {
        assert!(
            !should_use_gpu(520),
            "n=520 实测 GPU 慢 1944.8% ⇒ **∴ 必须**走 CPU**"
        );
        assert!(
            !should_use_gpu(30_000 - 1),
            "n<10k 落在实测平衡点以下 ⇒ **∴ 必须**走 CPU**"
        );
        assert!(
            should_use_gpu(1_000_000),
            "1 M 实测 GPU 快 96.9% ⇒ 必须走 GPU"
        );
        assert!(
            should_use_gpu(4_000_000),
            "4 M 实测 GPU 快 99.2% ⇒ 必须走 GPU"
        );
        #[cfg(feature = "gpu")]
        {
            const D: yanshi_gpu::DeviceClass = yanshi_gpu::DeviceClass::Discrete;
            let discrete = yanshi_gpu::threshold_for(D);
            assert!(
                yanshi_gpu::should_use_gpu_on(D, discrete),
                "阈值本身必须走 GPU（**边界闭合 ✓）"
            );
            assert!(
                !yanshi_gpu::should_use_gpu_on(D, discrete - 1),
                "**∴ 独显阈值下一像素**必须走 CPU（**边界闭合 ✓）"
            );
        }
        #[cfg(not(feature = "gpu"))]
        {
            assert!(
                should_use_gpu(GPU_MIN_PIXELS),
                "阈值本身必须走 GPU（**边界闭合 ✓）"
            );
            assert!(
                !should_use_gpu(GPU_MIN_PIXELS - 1),
                "**∴ 阈值下一像素**必须走 CPU（**边界闭合 ✓）"
            );
        }

        #[cfg(not(feature = "gpu"))]
        assert_eq!(
            GPU_MIN_PIXELS, 30_000,
            "阈值必须钉在第 285 轮八档实测的平衡点之上（3 倍余量）；**∴ 改它要**同时改实测依据**"
        );
    }
}

#[cfg(feature = "gpu")]
/// **★ GPU 量化自检（**`--features gpu` ＋ 有适配器时才跑 ✓）★**
pub mod selfcheck {
    use std::sync::OnceLock;

    /// **∴ 一次自检的结果 ✗**（**∴ 与 CPU 真值逐位对比 ✓）
    #[derive(Debug, Clone)]
    pub struct Report {
        /// **∴ 最大通道差 ✗**（**∴ 0 表示逐位相同 ✓）
        pub max_channel_delta: u32,
        /// **∴ 参与对比的像素数 ✗**
        pub pixels: usize,
        /// **∴ 说明 ✗**
        pub note: String,
    }

    static CACHE: OnceLock<Option<Report>> = OnceLock::new();

    /// **∴ 跑一次并缓存 ✓**（**∴ 没有适配器 ⇒ `None` ✓）
    #[must_use]
    pub fn run() -> Option<Report> {
        CACHE
            .get_or_init(|| match try_run() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("GPU 自检未完成：{e}");
                    None
                }
            })
            .clone()
    }

    /// **★ 委托给**独立 crate** ✗ ★**（第 301 轮 ✓）：
    fn try_run() -> Result<Option<Report>, String> {
        let lut = yanshi_render::color::srgb_encode_table();
        let quantizer = match yanshi_gpu::Quantizer::new(lut) {
            Ok(q) => q,
            Err(e) if e.starts_with("no_adapter") => return Ok(None),
            Err(e) => return Err(e),
        };
        let n: usize = 4096;
        let mut s: u32 = 0x51ED_2701;
        let mut pixels: Vec<f32> = Vec::with_capacity(n * 4);
        for _ in 0..n {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let a = ((s >> 20) & 0xFF) as f32 / 255.0;
            let f = |k: u32| ((s >> (k * 5)) & 0x1F) as f32 / 31.0;
            pixels.extend_from_slice(&[f(0) * a, f(1) * a, f(2) * a, a]);
        }
        let got = quantizer.quantize(&pixels, n, None)?;

        let mut b = yanshi_render::buffer::Buffer::new(0, 0, n as u32, 1);
        for i in 0..n {
            b.set_pixel(
                i as u32,
                0,
                [
                    pixels[i * 4],
                    pixels[i * 4 + 1],
                    pixels[i * 4 + 2],
                    pixels[i * 4 + 3],
                ],
            );
        }
        let want = b.to_rgba8_quantized(None);
        let mut max_delta = 0u32;
        for i in 0..n * 4 {
            max_delta = max_delta.max(u32::from(want[i].abs_diff(got[i])));
        }
        Ok(Some(Report {
            max_channel_delta: max_delta,
            pixels: n,
            note: format!(
                "GPU 量化自检（与 CPU 真值逐位对比）｜{}",
                quantizer.adapter_note()
            ),
        }))
    }
}
