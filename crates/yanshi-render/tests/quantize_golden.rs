//! **★ 量化路径的**黄金向量**判据 ✗ ★**（第 38 轮 ✓；**阶段一第 2 项的**判据先行**✓）。

use yanshi_render::buffer::Buffer;

/// **∴ 造一个 1×1 的缓冲**✗（**∴ 逐像素**路径**与之无关 ✓）** ✓✓
fn one_pixel(pixel: [f32; 4]) -> Buffer {
    let mut buffer = Buffer::new(0, 0, 1, 1);
    buffer.set_pixel(0, 0, pixel);
    buffer
}

/// **★ 黄金向量 ✗ ★**：**每条都写明**为什么这个期望值是对的 ✓**，
#[test]
fn quantization_matches_hand_checked_golden_bytes() {
    assert_eq!(
        one_pixel([1.0, 0.0, 0.0, 1.0]).to_rgba8_quantized(None),
        vec![255, 0, 0, 255],
        "**满值红**必须编码成 255 ✗（**编码表在 1.0 处必须给 1.0 ✓）"
    );
    assert_eq!(
        one_pixel([0.0, 0.0, 0.0, 0.0]).to_rgba8_quantized(None),
        vec![0, 0, 0, 0],
        "**全透明**必须是全 0 ✗（**不许留下预乘残值 ✓）"
    );
    assert_eq!(
        one_pixel([0.5, 0.5, 0.5, 1.0]).to_rgba8_quantized(None),
        vec![188, 188, 188, 255],
        "**线性 0.5** 必须编码成 188 ✗（**手算 0.7354 × 255 ≈ 188 ✓）"
    );
    assert_eq!(
        one_pixel([0.505_981_86, 0.505_981_86, 0.505_981_86, 1.0]).to_rgba8_quantized(None),
        vec![188, 188, 188, 255],
        "**必须发生 f16 往返** ✗：**跳过它**会把这里变成 189（**实测 ✓）\
         ⇒ **∴ 本用例**就是**SIMD／改写路径**的门 ✓"
    );
    assert_eq!(
        one_pixel([0.5, 0.5, 0.5, 0.5]).to_rgba8_quantized(Some([255, 255, 255, 255])),
        vec![255, 255, 255, 255],
        "**半透明灰 over 不透明白** ✗：**0.5 + 1.0×0.5 = 1.0 ⇒ 255 ✓"
    );
}
