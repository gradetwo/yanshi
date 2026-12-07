//
//
//
// **∴ 用法 ✗**：`cargo test -p yanshi-render --release --test clip_multiply_bench -- --nocapture`
use std::time::Instant;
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
fn bench_clip_multiply() {
    let (w, h) = (3840u32, 2160u32);
    let rounds = 5usize;
    let mut by_times = Vec::with_capacity(rounds);
    let mut plain_times = Vec::with_capacity(rounds);
    let mut alpha_only_times = Vec::with_capacity(rounds);
    for r in 0..rounds {
        let mut layer = Buffer::new(0, 0, w, h);
        fill(&mut layer, 0x1234_5678 ^ (r as u32));
        let mut mask = Buffer::new(0, 0, w, h);
        fill(&mut mask, 0x0bad_f00d);
        let mut a = layer.clone();
        let t = Instant::now();
        a.multiply_alpha_by(&mask);
        std::hint::black_box(a.pixels_mut()[0]);
        by_times.push(t.elapsed().as_secs_f64() * 1000.0);
        let mut b = layer.clone();
        let t = Instant::now();
        b.multiply_alpha(0.5);
        std::hint::black_box(b.pixels_mut()[0]);
        plain_times.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        let alphas: Vec<f32> = mask.pixels_mut().chunks_exact(4).map(|p| p[3]).collect();
        std::hint::black_box(alphas.iter().fold(0.0f32, |acc, v| acc + *v));
        alpha_only_times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let m_by = med(&mut by_times);
    let m_plain = med(&mut plain_times);
    let m_alpha = med(&mut alpha_only_times);
    println!("  ★ 4K｜multiply_alpha_by（**clipping ✓）中位 {m_by:.1} ms");
    println!("  ★ 4K｜multiply_alpha（**无 mask ✓）    中位 {m_plain:.1} ms");
    println!("  ★ 4K｜只取 alpha 到紧凑数组           中位 {m_alpha:.1} ms");
    println!(
        "  ⇒ mask 读取的额外代价 ≈ {:.1} ms｜若 5 层都 clip ⇒ 约 {:.0} ms",
        m_by - m_plain,
        (m_by - m_plain) * 5.0
    );
}
