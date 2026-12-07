//
//     ＋ **∴ 而** `render.rs:1257` 的 `Buffer::new`／`Buffer::filled` **在 4K 上是**：
//
//
// **∴ 用法 ✗**：`cargo test -p yanshi-render --release --test buffer_alloc_bench -- --nocapture`
use std::time::Instant;
use yanshi_render::buffer::Buffer;

#[test]
fn bench_buffer_alloc_4k() {
    let (w, h) = (3840u32, 2160u32);
    let rounds = 5usize;
    let mut new_times = Vec::with_capacity(rounds);
    let mut filled_times = Vec::with_capacity(rounds);
    let mut clone_times = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let t = Instant::now();
        let mut b = Buffer::new(0, 0, w, h);
        std::hint::black_box(b.pixels_mut().iter().fold(0.0f32, |a, v| a + *v));
        new_times.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        let mut f = Buffer::filled(0, 0, w, h, [0.25, 0.5, 0.75, 1.0]);
        std::hint::black_box(f.pixels_mut().iter().fold(0.0f32, |a, v| a + *v));
        filled_times.push(t.elapsed().as_secs_f64() * 1000.0);
        let src = Buffer::new(0, 0, w, h);
        let t = Instant::now();
        let mut c = src.clone();
        std::hint::black_box(c.pixels_mut().iter().fold(0.0f32, |a, v| a + *v));
        clone_times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let m_new = med(&mut new_times);
    let m_filled = med(&mut filled_times);
    let m_clone = med(&mut clone_times);
    println!("  ★ 4K｜Buffer::new（**分配 ＋ 清零 ✓）  中位 {m_new:.1} ms");
    println!("  ★ 4K｜Buffer::filled（**分配 ＋ 填 ✓）   中位 {m_filled:.1} ms");
    println!("  ★ 4K｜clone（**132.7 MB memcpy ✓）    中位 {m_clone:.1} ms");
    println!(
        "  ⇒ 132.7 MB 的等效带宽：分配 {:.1} GB/s｜memcpy {:.1} GB/s",
        132.7 / m_new * 1000.0 / 1024.0,
        2.0 * 132.7 / m_clone * 1000.0 / 1024.0
    );
}
