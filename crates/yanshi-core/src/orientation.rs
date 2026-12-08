//! EXIF Orientation（1–8）的**共用索引映射**：唯一的事实来源。

/// 方向变换后的输出尺寸 `(宽, 高)`：5–8 时宽高互换，其余不变。
pub fn output_size(width: usize, height: usize, orientation: u32) -> (usize, usize) {
    match orientation {
        5..=8 => (height, width),
        _ => (width, height),
    }
}

/// 输出像素 `(x, y)` 应取自源图哪个像素 `(sx, sy)`。
pub fn source_coord(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    orientation: u32,
) -> (usize, usize) {
    let (w, h) = (width, height);
    match orientation {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_swaps_only_for_5_to_8() {
        for orientation in 1..=4 {
            assert_eq!(output_size(3, 2, orientation), (3, 2), "方向 {orientation}");
        }
        for orientation in 5..=8 {
            assert_eq!(output_size(3, 2, orientation), (2, 3), "方向 {orientation}");
        }
        assert_eq!(output_size(3, 2, 0), (3, 2));
        assert_eq!(output_size(3, 2, 9), (3, 2));
    }

    #[test]
    fn source_coord_is_a_bijection_for_every_orientation() {
        for orientation in 1..=8 {
            let (w, h) = (3usize, 2usize);
            let (out_w, out_h) = output_size(w, h, orientation);
            let mut seen = std::collections::BTreeSet::new();
            for y in 0..out_h {
                for x in 0..out_w {
                    let (sx, sy) = source_coord(x, y, w, h, orientation);
                    assert!(sx < w && sy < h, "方向 {orientation} 取到界外源像素");
                    assert!(
                        seen.insert((sx, sy)),
                        "方向 {orientation} 的源像素 ({sx},{sy}) 被取了两次"
                    );
                }
            }
            assert_eq!(seen.len(), w * h, "方向 {orientation} 不是全置换");
        }
    }

    #[test]
    fn known_mappings_match_the_exif_table() {
        let (w, h) = (3usize, 2usize);
        assert_eq!(source_coord(0, 0, w, h, 1), (0, 0));
        assert_eq!(source_coord(0, 0, w, h, 2), (2, 0)); // 水平翻转：左上取源右上
        assert_eq!(source_coord(0, 0, w, h, 3), (2, 1)); // 180°：左上取源右下
        assert_eq!(source_coord(0, 0, w, h, 4), (0, 1)); // 垂直翻转：左上取源左下
        assert_eq!(source_coord(0, 0, w, h, 5), (0, 0)); // 转置：对角线不动点
        assert_eq!(source_coord(1, 0, w, h, 5), (0, 1)); // 转置：(x,y)↦(y,x)
        assert_eq!(source_coord(0, 0, w, h, 6), (0, 1)); // 顺时针 90°：左上取源左下
        assert_eq!(source_coord(0, 0, w, h, 7), (2, 1)); // 反转置：左上取源右下
        assert_eq!(source_coord(0, 0, w, h, 8), (2, 0)); // 逆时针 90°：左上取源右上
    }
}
