//
//
//
use std::time::Instant;

const N: usize = 3840 * 2160 * 4;

fn a_chunks(pixel: [f32; 4]) -> Vec<f32> {
    let mut v = vec![0.0f32; N];
    for c in v.chunks_exact_mut(4) {
        c.copy_from_slice(&pixel);
    }
    v
}

fn b_u128(pixel: [f32; 4]) -> Vec<f32> {
    let mut v = vec![0.0f32; N];
    let wide: u128 = unsafe { std::mem::transmute(pixel) };
    for c in v.chunks_exact_mut(4) {
        let bytes: &mut [u8; 16] = unsafe { &mut *(c.as_mut_ptr() as *mut [u8; 16]) };
        *bytes = wide.to_ne_bytes();
    }
    v
}

fn c_vec4(pixel: [f32; 4]) -> Vec<f32> {
    let packed: Vec<[f32; 4]> = vec![pixel; N / 4];
    let mut v = vec![0.0f32; N];
    let src: &[f32] = unsafe { std::slice::from_raw_parts(packed.as_ptr() as *const f32, N) };
    v.copy_from_slice(src);
    v
}

#[test]
fn bench_wider_write() {
    let pixel = [0.25f32, 0.5, 0.75, 1.0];
    let rounds = 5usize;
    let mut ta = Vec::new();
    let mut tb = Vec::new();
    let mut tc = Vec::new();
    for _ in 0..rounds {
        let t = Instant::now();
        let a = a_chunks(pixel);
        ta.push(t.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(a.iter().fold(0.0f32, |s, v| s + *v));
        let t = Instant::now();
        let b = b_u128(pixel);
        tb.push(t.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(b.iter().fold(0.0f32, |s, v| s + *v));
        let t = Instant::now();
        let c = c_vec4(pixel);
        tc.push(t.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(c.iter().fold(0.0f32, |s, v| s + *v));
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let (ma, mb, mc) = (med(&mut ta), med(&mut tb), med(&mut tc));
    println!(
        "  ★ 4K｜① 现状 chunks + copy_from_slice 中位 {ma:.1} ms（{:.1} GB/s）",
        132.7 / ma * 1000.0 / 1024.0
    );
    println!(
        "  ★ 4K｜② u128 宽写                     中位 {mb:.1} ms（{:.1} GB/s）",
        132.7 / mb * 1000.0 / 1024.0
    );
    println!(
        "  ★ 4K｜③ vec![[f32;4]] + 批量拷        中位 {mc:.1} ms（{:.1} GB/s）",
        132.7 / mc * 1000.0 / 1024.0
    );
    println!(
        "  ⇒ 最快 {:?}｜相对现状省 {:.1} ms",
        if mb < mc && mb < ma {
            "②"
        } else if mc < ma {
            "③"
        } else {
            "①（现状已最优）"
        },
        ma - mb.min(mc)
    );
}
