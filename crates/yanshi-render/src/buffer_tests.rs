#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::rect_coverage;

    #[test]
    fn buffer_pixel_roundtrip_and_bounds() {
        let mut buffer = Buffer::new(-2, -3, 4, 4);
        assert_eq!(buffer.origin(), (-2, -3));
        assert_eq!(buffer.bbox(), Bbox::new(-2.0, -3.0, 4.0, 4.0));
        buffer.set_pixel(1, 1, [0.25, 0.5, 0.5, 0.5]);
        assert_eq!(buffer.pixel(1, 1), [0.25, 0.5, 0.5, 0.5]);
        buffer.set_pixel(9, 9, [1.0; 4]);
        assert_eq!(buffer.pixel(9, 9), [0.0; 4]);
    }

    #[test]
    fn fill_coverage_sampled_takes_each_pixel_from_the_sampler() {
        let mut buffer = Buffer::new(0, 0, 4, 2);
        let coverage = Coverage::new_aligned(Bbox::new(0.0, 0.0, 4.0, 2.0), 1.0);
        buffer.fill_coverage_sampled(
            &coverage,
            |x, _y| {
                if x < 2 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                }
            },
            BlendMode::Normal,
            1.0,
        );
        let left = buffer.pixel(0, 0);
        let right = buffer.pixel(3, 0);
        assert!(left[0] > 0.9 && left[2] < 0.1, "左半必须红：{left:?}");
        assert!(right[2] > 0.9 && right[0] < 0.1, "右半必须蓝：{right:?}");
        let purple = (left[0] + right[0]) * 0.5;
        assert!(purple < 0.9, "不许出现两色平均：{purple}");
    }

    #[test]
    fn fill_coverage_sampled_feathers_only_the_alpha() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        let mut coverage = Coverage::new_aligned(Bbox::new(0.0, 0.0, 2.0, 1.0), 1.0);
        coverage.data[0] = 0.0;
        coverage.data[1] = 1.0;
        buffer.fill_coverage_sampled(
            &coverage,
            |_x, _y| [0.0, 1.0, 0.0, 1.0],
            BlendMode::Normal,
            1.0,
        );
        let untouched = buffer.pixel(0, 0);
        assert!(untouched[3] < 0.01, "覆盖率 0 处不许落笔：{untouched:?}");
        let painted = buffer.pixel(1, 0);
        assert!(
            painted[1] > 0.9 && painted[0] < 0.1 && painted[2] < 0.1,
            "必须是源色绿：{painted:?}"
        );
    }

    #[test]
    fn fill_coverage_respects_document_origin() {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        let coverage = rect_coverage(Bbox::new(1.0, 1.0, 2.0, 2.0));
        buffer.fill_coverage(&coverage, [1.0, 0.0, 0.0, 1.0], BlendMode::Normal, 1.0);
        assert_eq!(buffer.pixel(1, 1), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(buffer.pixel(0, 0)[3], 0.0);
        assert_eq!(buffer.pixel(3, 3)[3], 0.0);
    }

    #[test]
    fn composite_and_crop_follow_document_coordinates() {
        let mut base = Buffer::new(0, 0, 8, 8);
        let mut layer = Buffer::new(2, 2, 4, 4);
        layer.fill([0.0, 0.5, 0.0, 1.0]);
        base.composite(&layer, BlendMode::Normal, 1.0);
        assert_eq!(base.pixel(2, 2), [0.0, 0.5, 0.0, 1.0]);
        assert_eq!(base.pixel(5, 5), [0.0, 0.5, 0.0, 1.0]);
        assert_eq!(base.pixel(1, 1)[3], 0.0);

        let cropped = base.crop(&Bbox::new(3.0, 3.0, 2.0, 2.0));
        assert_eq!(cropped.bbox(), Bbox::new(3.0, 3.0, 2.0, 2.0));
        assert_eq!(cropped.pixel(0, 0), [0.0, 0.5, 0.0, 1.0]);
        assert!(base.crop(&Bbox::new(100.0, 100.0, 1.0, 1.0)).is_empty());
    }

    #[test]
    fn alpha_helpers_scale_premultiplied_pixels() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [0.4, 0.2, 0.0, 0.5]);
        buffer.multiply_alpha(0.5);
        assert_eq!(buffer.pixel(0, 0), [0.2, 0.1, 0.0, 0.25]);

        let mut mask = Buffer::new(0, 0, 1, 1);
        mask.set_pixel(0, 0, [0.0, 0.0, 0.0, 0.5]);
        let mut target = Buffer::new(0, 0, 1, 1);
        target.set_pixel(0, 0, [1.0, 0.0, 0.0, 1.0]);
        target.multiply_alpha_by(&mask);
        assert_eq!(target.pixel(0, 0), [0.5, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn export_matches_display_space() {
        let mut buffer = Buffer::new(0, 0, 1, 2);
        buffer.set_pixel(0, 0, [1.0, 1.0, 1.0, 1.0]);
        buffer.set_pixel(0, 1, [0.0, 0.0, 0.0, 0.0]);
        let bytes = buffer.to_rgba8(Some([255, 255, 255, 255]));
        assert_eq!(&bytes[0..4], &[255, 255, 255, 255]);
        assert_eq!(&bytes[4..8], &[255, 255, 255, 255]);
        let transparent = buffer.to_rgba8(None);
        assert_eq!(&transparent[4..8], &[0, 0, 0, 0]);
    }
}

#[cfg(test)]
mod quantize_parallel_tests {
    use super::*;

    fn pattern(w: u32, h: u32) -> Vec<f32> {
        let mut out = vec![0f32; (w as usize) * (h as usize) * 4];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for (i, v) in out.iter_mut().enumerate() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let alpha = if i % 4 == 3 {
                ((state >> 24) as f32) / 255.0
            } else {
                1.0
            };
            *v = if i % 4 == 3 {
                alpha
            } else {
                (((state >> 16) as f32) / 255.0) * alpha
            };
        }
        out
    }

    #[test]
    fn parallel_and_serial_quantization_are_bit_identical() {
        let (w, h) = (256u32, 256u32);
        let mut buffer = Buffer::new(0, 0, w, h);
        buffer.pixels = pattern(w, h);
        for bg in [None, Some([255u8, 255u8, 255u8, 255u8])] {
            let serial = buffer.to_rgba8_blocks(bg, Some(1)).0;
            let parallel = buffer.to_rgba8_blocks(bg, Some(4)).0;
            assert_eq!(serial.len(), parallel.len());
            let diff = serial
                .iter()
                .zip(parallel.iter())
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(
                diff, 0,
                "背景 {bg:?}：并行与串行有 {diff} 个字节不同 ⇒ **并行改变了像素**"
            );
        }
    }
}

#[cfg(test)]
mod copy_region_tests {
    use super::Buffer;
    use crate::alloc_probe;
    use yanshi_core::Bbox;

    fn sample(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(10, 20, w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x * 7 + y * 13) as f32;
                buffer.set_pixel(x, y, [t / 100.0, (t % 17.0) / 17.0, (t % 5.0) / 5.0, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn copy_region_into_matches_crop_and_allocates_nothing() {
        let source = sample(40, 30);
        let bbox = Bbox {
            x: 5.0,
            y: 25.0,
            w: 60.0,
            h: 40.0,
        };
        let expected = source.crop(&bbox);
        let mut out = Buffer::new(
            expected.origin_x,
            expected.origin_y,
            expected.width(),
            expected.height(),
        );
        alloc_probe::reset();
        let before = alloc_probe::snapshot();
        assert!(
            source.copy_region_into(&bbox, &mut out),
            "尺寸对得上就该成功"
        );
        let after = alloc_probe::snapshot();
        assert_eq!(
            before[2].1, after[2].1,
            "copy_region_into 不许自己分配（BufferFresh 计数不该变）"
        );
        assert_eq!(out.width(), expected.width());
        assert_eq!(out.height(), expected.height());
        for y in 0..out.height() {
            for x in 0..out.width() {
                assert_eq!(
                    out.pixel(x, y),
                    expected.pixel(x, y),
                    "第 ({x},{y}) 个像素与 crop 不一致"
                );
            }
        }
        let mut wrong = Buffer::new(0, 0, 1, 1);
        assert!(
            !source.copy_region_into(&bbox, &mut wrong),
            "目标尺寸不对时必须返回 false"
        );
    }

    /// blit_linear（第二包）：线性值直通写入——含 >1 的 HDR 值不截断、
    #[test]
    fn blit_linear_writes_values_verbatim_including_above_one() {
        let mut buffer = Buffer::new(0, 0, 3, 2);
        let rgb: Vec<f32> = vec![
            0.25, 0.5, 2.5, // (0,0)：含 >1
            1.0, 0.0, 0.125, // (1,0)
            0.0, 0.0, 0.0, // (2,0)
            3.0, 1.5, 0.75, // (0,1)
            0.1, 0.2, 0.3, // (1,1)
            0.9, 0.8, 0.7, // (2,1)
        ];
        buffer.blit_linear(0, 0, 3, 2, &rgb, 1.0);
        assert_eq!(buffer.pixel(0, 0), [0.25, 0.5, 2.5, 1.0]);
        assert_eq!(buffer.pixel(1, 0), [1.0, 0.0, 0.125, 1.0]);
        assert_eq!(buffer.pixel(0, 1), [3.0, 1.5, 0.75, 1.0]);
        assert_eq!(buffer.pixel(2, 1), [0.9, 0.8, 0.7, 1.0]);
    }

    #[test]
    fn blit_linear_opacity_scales_premultiplied_and_offset_clips() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        let rgb: Vec<f32> = vec![9.0, 9.0, 9.0, 0.4, 0.6, 0.8];
        buffer.blit_linear(-1, 0, 2, 1, &rgb, 0.5);
        assert_eq!(buffer.pixel(0, 0), [0.2, 0.3, 0.4, 0.5]);
        assert_eq!(buffer.pixel(1, 0), [0.0, 0.0, 0.0, 0.0]);
    }

    /// **超大尺寸不许回绕** ✓（2026-10-28，审计 Batch 2）：`u32::MAX × u32::MAX × 4`
    #[test]
    #[should_panic(expected = "Buffer 尺寸过大")]
    fn oversized_buffers_are_rejected_before_allocating() {
        let _ = Buffer::new(0, 0, u32::MAX, u32::MAX);
    }

    /// 边界：`doc_width/doc_height` 用饱和乘法 ✓（`step` 再大也不会绕回小值 ✗）。
    #[test]
    fn doc_extent_saturates_instead_of_wrapping() {
        let buffer = Buffer::new_stepped(0, 0, 2, 2, u32::MAX);
        assert_eq!(buffer.doc_width(), u32::MAX);
        assert_eq!(buffer.doc_height(), u32::MAX);
        assert_eq!(buffer.len(), 4, "缓冲像素数不受 step 影响");
    }

    #[test]
    fn erase_rgba8_scales_layer_by_one_minus_strength() {
        let mut buffer = Buffer::new(0, 0, 2, 2);
        buffer.set_pixel(0, 0, [0.4, 0.6, 0.8, 1.0]);
        buffer.set_pixel(1, 0, [0.4, 0.6, 0.8, 1.0]);
        buffer.set_pixel(0, 1, [0.2, 0.2, 0.2, 0.5]);
        let coeffs = [99, 88, 77, 255, 99, 88, 77, 128, 0, 0, 0, 0, 0, 0, 0, 0];
        buffer.erase_rgba8(0, 0, 2, 2, &coeffs, 1.0);
        assert_eq!(buffer.pixel(0, 0), [0.0; 4]);
        let half = buffer.pixel(1, 0);
        let keep = 127.0 / 255.0;
        for (got, want) in half.iter().zip([0.4, 0.6, 0.8, 1.0].iter()) {
            assert!((got - want * keep).abs() < 1e-6, "{got} vs {}", want * keep);
        }
        assert_eq!(buffer.pixel(0, 1), [0.2, 0.2, 0.2, 0.5]);
        assert_eq!(buffer.pixel(1, 1), [0.0; 4]);
        buffer.set_pixel(1, 1, [0.8, 0.8, 0.8, 0.8]);
        buffer.erase_rgba8(1, 1, 1, 1, &[0, 0, 0, 255], 0.5);
        assert_eq!(buffer.pixel(1, 1), [0.4, 0.4, 0.4, 0.4]);
    }

    #[test]
    fn erase_at_scales_one_pixel_and_ignores_zero_strength() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.5, 0.5, 0.5, 0.5]);
        buffer.set_pixel(1, 0, [0.5, 0.5, 0.5, 0.5]);
        buffer.erase_at(0, 0, 0.25);
        assert_eq!(buffer.pixel(0, 0), [0.375, 0.375, 0.375, 0.375]);
        buffer.erase_at(1, 0, 0.0);
        assert_eq!(buffer.pixel(1, 0), [0.5, 0.5, 0.5, 0.5]);
    }
}
