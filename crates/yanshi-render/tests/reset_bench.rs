//
//
use std::time::Instant;

const LEN: usize = 2400 * 700 * 4; // **∴ 4K 分带的图层缓冲 ✓

#[test]
fn bench_reset_zeroing() {
    let rounds = 7usize;
    let mut a = Vec::new();
    let mut b = Vec::new();
    let mut c = Vec::new();
    let mut keep: Vec<f32> = Vec::with_capacity(LEN);
    for _ in 0..rounds {
        let t = Instant::now();
        keep.clear();
        keep.resize(LEN, 0.0);
        let d1 = t.elapsed().as_secs_f64() * 1000.0;
        a.push(d1);
        let t = Instant::now();
        keep.clear();
        keep.resize(LEN, 0.0); // 长度补足
        keep.fill(0.0);
        let d2 = t.elapsed().as_secs_f64() * 1000.0;
        b.push(d2);
        let t = Instant::now();
        let fresh = vec![0.0f32; LEN];
        let d3 = t.elapsed().as_secs_f64() * 1000.0;
        c.push(d3);
        std::hint::black_box(keep.iter().fold(0.0f32, |s, v| s + *v));
        std::hint::black_box(fresh.iter().fold(0.0f32, |s, v| s + *v));
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|x, y| x.partial_cmp(y).unwrap());
        v[v.len() / 2]
    };
    let (ma, mb, mc) = (med(&mut a), med(&mut b), med(&mut c));
    println!("  ★ ① clear ＋ resize(len, 0.0)（**现状 ✓）中位 {ma:.2} ms");
    println!("  ★ ② clear ＋ resize ＋ fill(0.0)       中位 {mb:.2} ms");
    println!("  ★ ③ vec![0.0; len]（**新分配 ✓）        中位 {mc:.2} ms");
    println!(
        "  ⇒ 最快 {:?}",
        if mb < ma && mb < mc {
            "②"
        } else if mc < ma {
            "③"
        } else {
            "①"
        }
    );
}
