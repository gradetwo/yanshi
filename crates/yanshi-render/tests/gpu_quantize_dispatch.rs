//! **★ 渲染器的 GPU 分派：结果必须与纯 CPU **逐位相同**** ✗ ★**（第 308 轮 ✓；**目标第 7 条 ✓）。
#![cfg(feature = "gpu")]

use yanshi_render::buffer::Buffer;

#[test]
fn dispatch_matches_the_pure_cpu_result_bit_for_bit() {
    let (w, h) = (1024u32, 1024u32);
    assert!(
        (w * h) as usize >= yanshi_gpu::GPU_MIN_PIXELS,
        "本测试必须超过阈值"
    );

    let mut b = Buffer::new(0, 0, w, h);
    let mut s: u32 = 0x9E37_79B9;
    for y in 0..h {
        for x in 0..w {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let a = ((s >> 20) & 0xFF) as f32 / 255.0;
            let f = |k: u32| ((s >> (k * 5)) & 0x1F) as f32 / 31.0;
            b.set_pixel(x, y, [f(0) * a, f(1) * a, f(2) * a, a]);
        }
    }

    let got = b.to_rgba8_quantized(None);

    let mut want = vec![0u8; (w * h * 4) as usize];
    yanshi_render::rows::encode_quantized_rows(
        &b.pixels, &mut want, 0, h as usize, w as usize, None,
    );

    assert_eq!(got.len(), want.len(), "长度必须一致");
    let bad = (0..want.len()).filter(|&i| got[i] != want[i]).count();
    println!(
        "  GPU 分派：{}x{}（{} 像素，**阈值 {}）｜★ 不符字节 = {} ★",
        w,
        h,
        w * h,
        yanshi_gpu::GPU_MIN_PIXELS,
        bad
    );
    assert_eq!(
        bad, 0,
        "**∴ 分派后的结果**必须与纯 CPU **逐位相同****（**目标第 7 条 ✓）"
    );
}
