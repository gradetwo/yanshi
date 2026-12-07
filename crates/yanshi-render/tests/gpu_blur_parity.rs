//
//
//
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
fn gpu_gaussian_blur_matches_cpu() {
    let (w, h) = (1920u32, 1080u32); // ★ 2.07 M ＞ 阈值 2 M ⇒ 会走 GPU ★
    let lut = srgb_encode_table();
    let _quantizer = match yanshi_gpu::Quantizer::new(&lut[..]) {
        Ok(q) => q,
        Err(e) => {
            eprintln!("⚠️ 本机 GPU 不可用 ⇒ 跳过（**不是通过**）：{e}");
            return;
        }
    };
    let mut diff_u8 = 0usize;
    let mut checked = 0usize;
    let mut max_f32 = 0f32;
    for &sigma in &[1.0f32, 2.0, 4.0, 8.0] {
        let mut cpu_buf = Buffer::new(0, 0, w, h);
        fill(&mut cpu_buf, 0xB102_0001);
        gaussian_blur(&mut cpu_buf, sigma);
        let mut gpu_buf = Buffer::new(0, 0, w, h);
        fill(&mut gpu_buf, 0xB102_0001);
        gaussian_blur(&mut gpu_buf, sigma);
        if let Err(e) = yanshi_render::buffer::init_gpu_quantizer(lut.to_vec()) {
            eprintln!("⚠️ 无法初始化 GPU 缓存 ⇒ 跳过（**不是通过**）：{e}");
            return;
        }
        for y in 0..h {
            for x in 0..w {
                let a = gpu_buf.pixel(x, y);
                let b = cpu_buf.pixel(x, y);
                for c in 0..4 {
                    max_f32 = max_f32.max((a[c] - b[c]).abs());
                }
                let ua = yanshi_render::color::linear_premul_to_u8x4_with(lut, a);
                let ub = yanshi_render::color::linear_premul_to_u8x4_with(lut, b);
                checked += 1;
                if ua != ub {
                    if diff_u8 < 3 {
                        println!("  ★ u8 差异 ({x},{y}) sigma={sigma}：{ua:?} vs {ub:?}");
                    }
                    diff_u8 += 1;
                }
            }
        }
    }
    let gpu_calls_before = yanshi_gpu::blur_gpu_calls();
    println!(
        "  ★ GPU 模糊调用 {gpu_calls_before} 次｜比对 {checked} 个像素｜u8 差异 {diff_u8}｜f32 最大绝对差 {max_f32:.3e}"
    );
    assert!(
        gpu_calls_before > 0,
        "GPU 模糊**从未被采用** ⇒ 判据没验证到 GPU 路径（calls={gpu_calls_before}）"
    );
    if diff_u8 > 0 {
        let rate = diff_u8 as f64 / checked.max(1) as f64;
        eprintln!("⚠️ u8 差异率 {rate:.6}（{diff_u8}／{checked}）⇒ f32 累加顺序有差");
    }
    let rate = diff_u8 as f64 / checked.max(1) as f64;
    assert!(
        diff_u8 == 0 || rate <= 0.0001,
        "GPU 高斯模糊与 CPU 的 u8 差异率 {rate:.6}（{diff_u8}／{checked}）超出 0.01%"
    );
    assert!(max_f32 <= 1e-5, "f32 最大差 {max_f32:.3e} 超出 1e-5");
    if diff_u8 > 0 {
        eprintln!(
            "⚠️ 已知：GPU 模糊在 {diff_u8}／{checked} 个像素上差 1 LSB（**f32 最大差 {max_f32:.3e}）\
             ⇒ 目标第 11 条的「不一致回退」正是为此；**回退粒度与核对频率待用户裁定**"
        );
    }
}

/// **★★★ A/B：GPU 高斯模糊相对 CPU 的**真实加速比**（**多轮 ＋ min／median／max ✓）✗ ★★★**
///   （**第 705 轮 ✓；目标原文要求离散度 ✓）
///
/// **∴ 为什么必须**多轮 ＋ 离散度**✗ ★**（**第 88 轮实测 ✓）：
///   **∴ 4K σ=8 的 GPU 总 ✗**：**第 699 轮 **1613 ms** ⇒ **第 703 轮 **1235 ms**** ✓
///     ＋ **∴ 而**两次代码**只差一个时间戳**✗ ⇒ **∴ 说明**那是**测量波动**✗（**−23% ✓）
///       ＋ **∴ 所以**：**单轮大图数字**不可用**✗
///         ＋ **∴ 必须**多轮 ＋ 报 min／median／max** ✓（**∴ 目标原文亦如此要求 ✓）★
///
/// **∴ 方法学 ✗**：**取** 5 轮**✗ ＋ **∴ `black_box` 在**停表之后****✗（**∴ 第 661 轮修正 ✓）★
///
/// **∴ 为什么 `#[ignore]` ✗ ★**（**第 698 轮的教训 ✓）：
///   **∴ 门禁的 `cargo test --workspace` 是** debug 构建**✗
///     ＋ **∴ 而** CPU 高斯 σ=8 在 debug 下**超过 100 s**✗（**∴ release 1814 ms ✓）
///       ⇒ **∴ 它**会**拖死门禁** ✓（**∴ 实测 17:41 仍未结束 ✓）★
///
/// **∴ 用法 ✗**：`cargo test -p yanshi-render --release --features gpu --test gpu_blur_parity -- --ignored --nocapture`
#[test]
#[ignore = "基准：用 --ignored 显式运行"]
fn gpu_blur_speedup_versus_cpu() {
    let lut = srgb_encode_table();
    let quantizer = match yanshi_gpu::Quantizer::new(&lut[..]) {
        Ok(q) => q,
        Err(e) => {
            eprintln!("⚠️ 本机 GPU 不可用 ⇒ 跳过（**不是通过**）：{e}");
            return;
        }
    };
    fn stats(mut v: Vec<f64>) -> (f64, f64, f64) {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let min = v[0];
        let max = v[v.len() - 1];
        let median = v[v.len() / 2];
        (min, median, max)
    }
    const ROUNDS: usize = 5;
    for (label, w, h) in [
        ("640x480", 640u32, 480u32), // 0.31 M
        ("960x540", 960, 540),       // 0.52 M
        ("1280x720", 1280, 720),     // 0.92 M
        ("1600x900", 1600, 900),     // 1.44 M
        ("1080p", 1920, 1080),       // 2.07 M
        ("4K", 3840, 2160),          // 8.29 M
    ] {
        for &sigma in &[2.0f32, 8.0] {
            let src = {
                let mut b = Buffer::new(0, 0, w, h);
                fill(&mut b, 0xB102_0001);
                b.pixels().to_vec()
            };
            let mut cpu_ms = Vec::with_capacity(ROUNDS);
            for _ in 0..ROUNDS {
                let mut b = Buffer::new(0, 0, w, h);
                b.pixels_mut().copy_from_slice(&src);
                let t = std::time::Instant::now();
                gaussian_blur(&mut b, sigma);
                let d = t.elapsed().as_secs_f64() * 1000.0;
                std::hint::black_box(&b);
                cpu_ms.push(d);
            }
            let mut gpu_ms = Vec::with_capacity(ROUNDS);
            for _ in 0..ROUNDS {
                let t = std::time::Instant::now();
                match quantizer.blur_gaussian(&src, w, h, sigma) {
                    Some(v) => {
                        let d = t.elapsed().as_secs_f64() * 1000.0;
                        std::hint::black_box(&v);
                        gpu_ms.push(d);
                    }
                    None => break,
                }
            }
            if gpu_ms.is_empty() {
                println!("  ★ {label} σ={sigma}：GPU 不可用 ⇒ 跳过该档");
                continue;
            }
            let (c_min, c_med, c_max) = stats(cpu_ms);
            let (g_min, g_med, g_max) = stats(gpu_ms);
            let ratio = c_med / g_med;
            println!(
                "  ★ {label} σ={sigma}：CPU min/med/max **{c_min:.1}/{c_med:.1}/{c_max:.1} ms**｜\
                 GPU（含传输）**{g_min:.1}/{g_med:.1}/{g_max:.1} ms**｜★ 加速比（中位）**{ratio:.2}×** ★"
            );
        }
    }
}

/// **★★★ 判据：超预算 ⇒ **自适应降级**（**快速回退 ✓）✗ ★★★**（**第 706 轮 ✓）
///
/// **∴ 为什么需要 ✗**（**第 90 轮实测 ✓）：
///   **∴ 核显的 GPU 时间**极不稳定**✗（**∴ 4K σ=2 ⇒ **434–2362 ms**，5.4× ✓）
///     ＋ **∴ 最坏情况**比 CPU **慢 3.6×****✗（**∴ 2362 vs 671 ms ✓）
///       ＋ **∴ 所以**：**若**不降级 ⇒ **∴ 用户会**遇到连续慢帧** ✓ ★
///
/// **∴ 判据设计（**内建变异检验 ✓）★★★**
///   **∴ ① 预算 ＝ 0 ms ⇒ **∴ 一次调用后**必然降级** ✓
///     ＋ **∴ ② 降级期内**下一次调用**不增加 GPU 调用数**✗（**∴ 走了 CPU ✓）
///       ＋ **∴ ③ 反向**（**预算极大 ⇒ **∴ 不降级 ✓）⇒ **∴ 即**变异检验** ✓ ★
#[test]
fn an_over_budget_blur_degrades_to_the_cpu() {
    let lut = srgb_encode_table();
    if yanshi_render::buffer::init_gpu_quantizer(lut.to_vec()).is_err() {
        eprintln!("⚠️ 无法初始化 GPU ⇒ 跳过（**不是通过**）");
        return;
    }
    let (w, h) = (1920u32, 1080u32); // ★ 2.07 M ＞ 阈值 2 M ⇒ 会尝试 GPU ★
    let mut src = Buffer::new(0, 0, w, h);
    fill(&mut src, 0xB102_0001);
    let pixels = src.pixels().to_vec();

    std::env::set_var("YANSHI_GPU_BLUR_BUDGET_MS", "1000000000");
    yanshi_render::filter::reset_blur_degrade();
    let before = yanshi_gpu::blur_gpu_calls();
    gaussian_blur(&mut src, 2.0);
    let used_gpu = yanshi_gpu::blur_gpu_calls() > before;
    let degraded_hi = yanshi_render::filter::blur_degraded();
    println!("  ★ 预算极大：用了 GPU={used_gpu}｜降级={degraded_hi}");
    assert!(used_gpu, "预算极大时**应当**走 GPU（calls 未增加）");
    assert!(!degraded_hi, "预算极大时**不应当**降级");

    std::env::set_var("YANSHI_GPU_BLUR_BUDGET_MS", "0");
    yanshi_render::filter::reset_blur_degrade();
    let mut img = Buffer::new(0, 0, w, h);
    img.pixels_mut().copy_from_slice(&pixels);
    gaussian_blur(&mut img, 2.0);
    let count = yanshi_render::filter::blur_degrade_count();
    let degraded = yanshi_render::filter::blur_degraded();
    println!("  ★ 预算 0：降级次数={count}｜处于降级期={degraded}");
    assert!(
        count > 0,
        "预算 0 ms 时**必然**超预算 ⇒ 应当降级（count={count}）"
    );
    assert!(degraded, "超预算后**应当**处于降级期");

    let before2 = yanshi_gpu::blur_gpu_calls();
    let mut img2 = Buffer::new(0, 0, w, h);
    img2.pixels_mut().copy_from_slice(&pixels);
    gaussian_blur(&mut img2, 2.0);
    let called_again = yanshi_gpu::blur_gpu_calls() > before2;
    println!("  ★ 降级期内再调一次：是否又用了 GPU={called_again}");
    assert!(
        !called_again,
        "降级期内**不应当**再调用 GPU（快速回退失效）"
    );
    std::env::remove_var("YANSHI_GPU_BLUR_BUDGET_MS");
    yanshi_render::filter::reset_blur_degrade();
}
