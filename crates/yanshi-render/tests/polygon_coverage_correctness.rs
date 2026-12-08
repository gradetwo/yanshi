//! **★ 多边形覆盖度的**正确性**判据 ✗ ★**（2026-10-16 ✓）

use yanshi_render::geometry::{point_in_polygon, polygon_coverage};

#[test]
fn triangle_coverage_is_exactly_half_of_its_bbox() {
    let triangle = [(20.0, 20.0), (180.0, 20.0), (100.0, 130.0)];
    let coverage = polygon_coverage(&triangle, 4);
    let expected_bbox = (180.0 - 20.0) * (130.0 - 20.0);

    assert_eq!(
        coverage.width, 160,
        "bbox 宽度必须来自**全部点** ✓（实测 {} ✓）",
        coverage.width
    );
    assert_eq!(
        coverage.height, 110,
        "bbox 高度必须来自**全部点** ✓（实测 {} ✓）",
        coverage.height
    );

    let sum: f32 = coverage.data.iter().copied().sum();
    let expected_half = (expected_bbox / 2.0) as f32;
    assert!(
        (sum - expected_half).abs() < 1.0,
        "三角形覆盖度之和必须 ≈ bbox 面积的一半（实测 {sum} ✓，期望 ≈ {expected_half} ✓）\
         ⇒ 明显偏小 ⇒ 栅格化漏了面积 ✓；若等于 {expected_bbox} ⇒ 退化成了矩形 ✓"
    );

    let max = coverage.data.iter().copied().fold(0.0f32, f32::max);
    assert!(
        (max - 1.0).abs() < 1e-6,
        "最大覆盖度必须是 1.0（实测 {max} ✓）⇒ 否则整块偏淡 ✓"
    );
}

#[test]
fn triangle_interior_and_exterior_are_classified() {
    let triangle = [(20.0, 20.0), (180.0, 20.0), (100.0, 130.0)];

    assert!(
        point_in_polygon(100.0, 40.0, &triangle),
        "三角形内的点必须判为**内** ✓"
    );
    assert!(
        point_in_polygon(100.0, 110.0, &triangle),
        "靠近底边的内点也必须判为**内** ✓"
    );
    assert!(
        !point_in_polygon(30.0, 120.0, &triangle),
        "**bbox 内、但三角形外**的点必须判为**外** ✓（这条正是「只按矩形」会漏掉的那类点 ✓）"
    );
    assert!(
        !point_in_polygon(5.0, 140.0, &triangle),
        "完全在外的点必须判为**外** ✓"
    );
}

#[test]
fn rectangle_polygon_is_fully_covered() {
    let rectangle = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
    let coverage = polygon_coverage(&rectangle, 4);
    let sum: f32 = coverage.data.iter().copied().sum();

    assert!(
        (sum - 100.0).abs() < 1e-3,
        "矩形多边形应当**全满**（实测 {sum} ✓，期望 100 ✓）"
    );
}
