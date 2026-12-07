//
//
//
//
//
//
// **∴ 跑法 ✗**：`cargo test -p yanshi-render --features gpu --test gpu_blur_first_use`
#![cfg(feature = "gpu")]

use yanshi_render::buffer::Buffer;
use yanshi_render::color::srgb_encode_table;
use yanshi_render::filter::gaussian_blur;

fn fill(buf: &mut Buffer, seed: u32) {
    let mut st = seed | 1;
    for px in buf.pixels_mut().chunks_exact_mut(4) {
        st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let a = ((st >> 9) & 0xff) as f32 / 255.0;
        let b = ((st >> 17) & 0xff) as f32 / 255.0;
        px.copy_from_slice(&[a * b, a * (1.0 - b), a * 0.5, a]);
    }
}

#[test]
fn the_first_big_blur_uses_the_gpu_when_one_is_available() {
    let (w, h) = (1920u32, 1080u32);
    let lut = srgb_encode_table();
    let probe = yanshi_gpu::Quantizer::new(&lut[..]);
    if probe.is_err() {
        eprintln!("⚠️ 本机 GPU 不可用 ⇒ 跳过（**不是通过**）");
        return;
    }
    let was_empty = yanshi_render::buffer::clear_quantizer_cache_for_test();
    println!("  ★ 起始缓存为空：{was_empty}（**本判据要的就是空 ✓）");

    yanshi_render::set_gpu_disabled(false);
    yanshi_render::filter::reset_blur_degrade();
    let before = yanshi_gpu::blur_gpu_calls();
    let mut buf = Buffer::new(0, 0, w, h);
    fill(&mut buf, 0xB102_0001);
    gaussian_blur(&mut buf, 2.0);
    let used = yanshi_gpu::blur_gpu_calls() > before;
    println!("  ★ 第一帧（**空缓存 ✓）1080p σ=2 ⇒ 走了 GPU：{used}");
    assert!(
        used,
        "有 GPU 而**第一帧的大滤镜**没走 GPU ⇒ \
         说明它还在等量化路去创建设备（用户裁定「有 gpu 用就打开能加速且有收益的功能」）"
    );

    yanshi_render::set_gpu_disabled(true);
    yanshi_render::filter::reset_blur_degrade();
    let before_off = yanshi_gpu::blur_gpu_calls();
    let mut buf = Buffer::new(0, 0, w, h);
    fill(&mut buf, 0xB102_0002);
    gaussian_blur(&mut buf, 2.0);
    let used_off = yanshi_gpu::blur_gpu_calls() > before_off;
    yanshi_render::set_gpu_disabled(false);
    println!("  ★ --gpu off（**set_gpu_disabled(true) ✓）1080p σ=2 ⇒ 走了 GPU：{used_off}");
    assert!(
        !used_off,
        "`--gpu off` 之下仍然走了 GPU ⇒ **∴ 那个参数**说了假话**（目标第 7 条）"
    );

    let threshold = yanshi_render::filter::blur_min_pixels_for_cached_device()
        .expect("方向①已经创建过设备 ⇒ 这里应当读得到门槛");
    let (w2, h2) = (960u32, 540u32); // 0.52 M
    let count2 = (w2 as usize) * (h2 as usize);
    yanshi_render::filter::reset_blur_degrade();
    let before_small = yanshi_gpu::blur_gpu_calls();
    let mut buf = Buffer::new(0, 0, w2, h2);
    fill(&mut buf, 0xB102_0003);
    gaussian_blur(&mut buf, 2.0);
    let used_small = yanshi_gpu::blur_gpu_calls() > before_small;
    let should = count2 >= threshold;
    println!(
        "  ★ 门槛 {threshold} px｜960x540 ＝ {count2} px ⇒ 应当走 GPU：{should}｜实际走了：{used_small}"
    );
    assert_eq!(
        used_small, should,
        "960×540 的取舍与缓存设备的门槛不一致（门槛 {threshold}）⇒ \
         分档没生效，或门槛与实现不同源"
    );
}
