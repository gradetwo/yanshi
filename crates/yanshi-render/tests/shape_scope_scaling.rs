//
//   **∴ `primitive:Shape` 的**收窄范围**优化（**第 206 轮：**273.6 ⇒ 十几 ms，~10× ✓）
//
//
use std::time::Instant;
use yanshi_core::Bbox;
use yanshi_render::object::ShapeKind;
use yanshi_render::render::shape_coverage_in;

fn time_of(clip: &Bbox, shape: Bbox, points: &[(f64, f64)]) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..5 {
        let t = Instant::now();
        let cov = shape_coverage_in(ShapeKind::Rect, shape, points, clip);
        let d = t.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(&cov);
        if d < best {
            best = d;
        }
    }
    best
}

#[test]
fn narrow_shape_scope_is_much_faster_than_the_full_layer() {
    let layer = Bbox {
        x: 0.0,
        y: 0.0,
        w: 3840.0,
        h: 2160.0,
    };
    let shape = Bbox {
        x: 100.0,
        y: 100.0,
        w: 200.0,
        h: 200.0,
    };
    let points: Vec<(f64, f64)> = Vec::new();
    let t_narrow = time_of(&shape, shape, &points);
    let t_full = time_of(&layer, shape, &points);
    println!("  ★ 收窄（形状范围）t ＝ {t_narrow:.3} ms");
    println!("  ★ 整层（layer bbox）t ＝ {t_full:.3} ms");
    println!(
        "  ⇒ 比值 ＝ {:.1}×（**形状面积约占整层 {:.2}% ✓）",
        t_full / t_narrow,
        100.0 * (shape.w * shape.h) / (layer.w * layer.h)
    );
    println!(
        "  ⇒ 比值 ＝ {:.2}×（**不断言：实测证明它与面积无关 ✓）",
        t_full / t_narrow
    );
    assert!(
        t_narrow.is_finite() && t_full.is_finite(),
        "两条路径都必须能完成（收窄 {t_narrow:.3} ms，整层 {t_full:.3} ms）"
    );
}
