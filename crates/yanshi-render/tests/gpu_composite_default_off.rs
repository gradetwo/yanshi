//
//
//     ```
//     ```
//
//
//
// **∴ 跑法 ✗**：`cargo test -p yanshi-render --features gpu --test gpu_composite_default_off`
#![cfg(feature = "gpu")]

use yanshi_render::blend::BlendMode;
use yanshi_render::buffer::{
    gpu_composite_calls, init_gpu_quantizer, reset_gpu_composite_calls, Buffer,
};
use yanshi_render::color::srgb_encode_table;

/// **∴ 确定性填充（**预乘不变式：rgb ≤ alpha ✓）★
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
fn the_layer_composite_stays_off_the_gpu_by_default() {
    let (w, h) = (1024u32, 1024u32);
    let lut = srgb_encode_table();
    if init_gpu_quantizer(lut.to_vec()).is_err() {
        eprintln!("⚠️ 本机 GPU 不可用 ⇒ 跳过（**不是通过**）");
        return;
    }

    std::env::remove_var("YANSHI_GPU_COMPOSITE");
    let mut layer = Buffer::new(0, 0, w, h);
    fill(&mut layer, 0xC0FF_EE01);
    reset_gpu_composite_calls();
    let mut acc = Buffer::new(0, 0, w, h);
    fill(&mut acc, 0x5EED_0001);
    acc.composite_with_layer(&layer, BlendMode::Normal, 1.0);
    let default_calls = gpu_composite_calls();
    println!("  ★ 默认：GPU 合成采用 {default_calls} 次（**应为 0 ✓）");
    assert_eq!(
        default_calls, 0,
        "默认必须走 CPU：用户裁定「放弃纯 GPU 路线」＋ 合成走 GPU 实测 0.54–0.56×（负收益）⇒ \
         谁把默认打开或去掉开关，都会让这条红"
    );

    std::env::set_var("YANSHI_GPU_COMPOSITE", "1");
    reset_gpu_composite_calls();
    let mut acc = Buffer::new(0, 0, w, h);
    fill(&mut acc, 0x5EED_0001);
    acc.composite_with_layer(&layer, BlendMode::Normal, 1.0);
    let forced_calls = gpu_composite_calls();
    std::env::remove_var("YANSHI_GPU_COMPOSITE");
    println!("  ★ 显式打开：GPU 合成采用 {forced_calls} 次（**应 > 0 ✓）");
    assert!(
        forced_calls > 0,
        "显式设 YANSHI_GPU_COMPOSITE=1 之后仍然没走 GPU ⇒ 这个开关成了空操作 ⇒ \
         **∴ 方向①的 0 次就不能说明「默认关闭」✗ 而只能说明「整条路坏了」**"
    );
}
