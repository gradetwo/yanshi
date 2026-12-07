//
//
//
// **∴ 用法 ✗**：`cargo test -p yanshi-render --release --test layer_fusion_bench -- --nocapture`
use std::time::Instant;
use yanshi_render::blend::BlendMode;
use yanshi_render::buffer::Buffer;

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
fn bench_layer_opacity_fusion() {
    let (w, h) = (3840u32, 2160u32);
    let rounds = 5usize;
    let mut a_times = Vec::with_capacity(rounds);
    let mut b_times = Vec::with_capacity(rounds);
    for r in 0..rounds {
        let mut layer = Buffer::new(0, 0, w, h);
        fill(&mut layer, 0x1234_5678 ^ (r as u32));
        let mut base = Buffer::new(0, 0, w, h);
        fill(&mut base, 0x9e37_79b9);
        let mut layer_a = layer.clone();
        let mut acc_a = base.clone();
        let mut acc_b = base.clone();
        let t = Instant::now();
        layer_a.multiply_alpha(0.5);
        acc_a.composite(&layer_a, BlendMode::Normal, 1.0);
        std::hint::black_box(acc_a.pixels_mut()[0]);
        a_times.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        acc_b.composite_with_layer(&layer, BlendMode::Normal, 0.5);
        std::hint::black_box(acc_b.pixels_mut()[0]);
        b_times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    a_times.sort_by(|x, y| x.partial_cmp(y).unwrap());
    b_times.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let am = a_times[rounds / 2];
    let bm = b_times[rounds / 2];
    println!(
        "  ★ 4K 单层｜A（整层乘＋合成）中位 {am:.1} ms（min {:.1}｜max {:.1}）",
        a_times[0],
        a_times[rounds - 1]
    );
    println!(
        "  ★ 4K 单层｜B（融合）        中位 {bm:.1} ms（min {:.1}｜max {:.1}）",
        b_times[0],
        b_times[rounds - 1]
    );
    println!(
        "  ⇒ ★ 真实路径对比（**无克隆**）：省 {:.1} ms／层（{:.1}%）｜若 5 层 ⇒ 约 {:.0} ms",
        am - bm,
        (am - bm) / am * 100.0,
        (am - bm) * 5.0
    );
}
