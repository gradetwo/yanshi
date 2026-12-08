//! **笔触总弧长**：`hokusai` 的 `pressure_shape` / `stroke_taper` 都靠它算进度。

/// 折线的总弧长（`f32` 累加，与原来的 `.windows(2).map(...).sum::<f32>()` 逐位一致）。
pub fn total_length(points: &[(f64, f64, f64)]) -> f32 {
    points
        .windows(2)
        .map(|w| {
            let dx = (w[1].0 - w[0].0) as f32;
            let dy = (w[1].1 - w[0].1) as f32;
            (dx * dx + dy * dy).sqrt()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::total_length;

    #[test]
    fn straight_line_is_its_length() {
        let points = [(0.0, 0.0, 1.0), (3.0, 4.0, 1.0)];
        assert!(
            (total_length(&points) - 5.0).abs() < 1e-4,
            "3-4-5 直角三角的斜边"
        );
    }

    #[test]
    fn empty_and_single_are_zero() {
        assert_eq!(total_length(&[]), 0.0);
        assert_eq!(total_length(&[(1.0, 2.0, 1.0)]), 0.0);
    }

    #[test]
    fn multi_segment_sums() {
        let points = [(0.0, 0.0, 1.0), (3.0, 4.0, 1.0), (3.0, 14.0, 1.0)];
        assert!((total_length(&points) - 15.0).abs() < 1e-4, "5 + 10 = 15");
    }
}
