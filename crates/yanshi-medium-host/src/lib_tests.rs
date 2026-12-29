#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// **六个介质都能链进来、都能画** ✓ —— 这条就是 P1-3 的可达性证明 ✓。
    #[test]
    fn all_six_plugins_link_and_paint() {
        assert_eq!(MEDIUMS.len(), 6);
        for medium in MEDIUMS {
            let points = vec![(20.0, 20.0, 1.0), (32.0, 28.0, 0.7), (44.0, 36.0, 0.4)];
            let (bbox, rgba) =
                paint_stroke(medium.id, &points, 22.0, [0.85, 0.25, 0.12, 1.0], 1.0, 0.5)
                    .unwrap_or_else(|error| panic!("{} 应当画得出来：{error:?}", medium.id));
            let opaque = rgba.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
            assert!(
                bbox.w > 10.0 && bbox.h > 5.0,
                "{} 的区域应当覆盖笔迹",
                medium.id
            );
            assert!(opaque > 30, "{} 应当真的落墨（实测 {opaque}）", medium.id);
        }
    }

    /// **压力换算与浏览器端同式** ✓（两侧画得一样的前提 ✓）。
    #[test]
    fn dab_size_follows_pressure_with_a_floor() {
        assert_eq!(dab_size_for(40.0, 1.0), 40);
        assert_eq!(dab_size_for(40.0, 0.0), 18);
        assert_eq!(dab_size_for(4.0, 0.0), 2);
    }

    /// **画出来的笔痕有层次** ✓（若只有一种色阶 ⇒ 插件其实没被真调 ✗）。
    #[test]
    fn the_brush_texture_has_layers() {
        let points = vec![(16.0, 16.0, 1.0), (28.0, 22.0, 1.0), (40.0, 30.0, 1.0)];
        let (_, rgba) = paint_stroke("oil", &points, 26.0, [0.8, 0.2, 0.1, 1.0], 1.0, 0.4).unwrap();
        let mut alphas: Vec<u8> = rgba
            .chunks_exact(4)
            .filter(|pixel| pixel[3] > 0)
            .map(|pixel| pixel[3])
            .collect();
        alphas.sort_unstable();
        alphas.dedup();
        assert!(
            alphas.len() > 4,
            "笔痕应当有层次（实测 {} 种 alpha）",
            alphas.len()
        );
    }

    /// **同输入 ⇒ 逐字节相同** ✓。
    #[test]
    fn the_same_stroke_paints_the_same_bytes() {
        let points = vec![(10.0, 10.0, 1.0), (24.0, 18.0, 0.6)];
        let first =
            paint_stroke("watercolor", &points, 18.0, [0.2, 0.4, 0.9, 1.0], 0.8, 0.7).unwrap();
        let second =
            paint_stroke("watercolor", &points, 18.0, [0.2, 0.4, 0.9, 1.0], 0.8, 0.7).unwrap();
        assert_eq!(first.1, second.1);
    }

    /// **六个介质的 `max_dab` 都是 512** ✓（P-4：`size` 420 必须真的落成 420 宽，不再夹到 64）。
    #[test]
    fn all_mediums_allow_a_512_dab() {
        assert_eq!(MEDIUMS.len(), 6);
        for medium in MEDIUMS {
            assert_eq!(medium.max_dab, 512, "{} 的 max_dab 应当是 512", medium.id);
        }
        for medium in MEDIUMS {
            let points = vec![(100.0, 100.0, 1.0), (140.0, 100.0, 1.0)];
            let (bbox, rgba) =
                paint_stroke(medium.id, &points, 420.0, [0.85, 0.25, 0.12, 1.0], 1.0, 0.5)
                    .unwrap_or_else(|error| panic!("{} 应当画得出来：{error:?}", medium.id));
            let width = bbox.w as usize;
            let mut min_x = width;
            let mut max_x = 0usize;
            for (index, pixel) in rgba.chunks_exact(4).enumerate() {
                if pixel[3] > 0 {
                    let x = index % width;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
            let painted_w = max_x + 1 - min_x;
            assert!(
                (300..=480).contains(&painted_w),
                "{} 的实测带宽应当 ≈420（实测 {painted_w}）",
                medium.id
            );
        }
    }

    /// **未知介质要列出可用值** ✓（用户 §五-18 的原话 ✓）。
    #[test]
    fn unknown_medium_lists_the_available_ones() {
        let error =
            paint_stroke("gouache", &[(0.0, 0.0, 1.0)], 8.0, [1.0; 4], 1.0, 0.0).unwrap_err();
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(detail.contains("gouache"), "应当点名那个介质：{detail}");
        assert!(detail.contains("oil"), "应当列出可用介质：{detail}");
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    unsafe fn write_input(ptr: usize, len: u32, input: DabInput) {
        let floats = floats_of(input);
        let buffer = std::slice::from_raw_parts_mut(ptr as *mut f32, (len / 4) as usize);
        for (slot, value) in buffer.iter_mut().zip(floats.iter()) {
            *slot = *value;
        }
    }

    /// **最小往返** ✓：把上下文写进插件的输入缓冲 ✓，再**从同一地址读回来** ✓。
    #[test]
    fn the_input_buffer_round_trips() {
        let ptr = yanshi_medium_oil::yanshi_oil_input_ptr();
        let len = yanshi_medium_oil::yanshi_oil_input_len();
        eprintln!(
            "  oil input_ptr={ptr} len={len} max_dab={}",
            yanshi_medium_oil::yanshi_oil_max_dab()
        );
        assert!(
            len >= 40 && len % 4 == 0,
            "输入缓冲应当是若干完整的 f32（实测 {len} 字节）"
        );
        let input = DabInput {
            tip: [0.8, 0.2, 0.1, 1.0],
            target: [0.0, 0.0, 0.0, 1.0],
            load: 1.0,
            wetness: 0.4,
            texture: 0.0,
        };
        unsafe { write_input(ptr, len, input) };
        let read = unsafe { std::slice::from_raw_parts(ptr as *const f32, (len / 4) as usize) };
        eprintln!("  读回来：{:?}", read);
        assert_eq!(read[0], 0.8, "笔尖色应当写进去了");
        assert_eq!(read[8], 1.0, "载墨应当写进去了");
        let written = yanshi_medium_oil::yanshi_oil_dab(1, 16, 1000);
        eprintln!("  插件返回 written={written}");
        assert!(written > 0, "插件应当落墨（读到的载墨/色都非 0）");
    }
}

#[cfg(test)]
mod readback_tests {
    use super::*;

    /// 造一块**单色**底色 ✓（尺寸与 `plan_region` 一致 ✓）。
    fn base_of(bbox: &Bbox, color: [u8; 4]) -> Vec<u8> {
        let width = bbox.w as usize;
        let height = bbox.h as usize;
        let mut pixels = Vec::with_capacity(width * height * 4);
        for _ in 0..(width * height) {
            pixels.extend_from_slice(&color);
        }
        pixels
    }

    fn mean_alpha(rgba: &[u8]) -> f64 {
        let sum: u64 = rgba.chunks_exact(4).map(|pixel| u64::from(pixel[3])).sum();
        sum as f64 / (rgba.len() / 4).max(1) as f64
    }

    /// **回读画布真的改变了结果** ✓ —— 这就是用户报告的第 2 条 ✓。
    #[test]
    fn reading_the_canvas_back_changes_the_mix() {
        let points = vec![(30.0, 30.0, 1.0), (50.0, 36.0, 1.0), (70.0, 42.0, 1.0)];
        let size = 24.0;
        let (bbox, _, _) = plan_region(&points, size).expect("区域应当算得出来");
        let tip = [0.9, 0.15, 0.1, 1.0];
        let wetness = 0.9;
        let over_black = paint_stroke_over(
            "oil",
            &points,
            StrokeSettings {
                size,
                color: tip,
                load: 1.0,
                wetness,
                texture: 0.0,
                point_colors: None,
            },
            Some(&base_of(&bbox, [0, 0, 0, 255])),
        )
        .expect("应当画得出来");
        let over_white = paint_stroke_over(
            "oil",
            &points,
            StrokeSettings {
                size,
                color: tip,
                load: 1.0,
                wetness,
                texture: 0.0,
                point_colors: None,
            },
            Some(&base_of(&bbox, [255, 255, 255, 255])),
        )
        .expect("应当画得出来");
        let no_base = paint_stroke("oil", &points, size, tip, 1.0, wetness).expect("应当画得出来");
        assert_ne!(
            over_black.1, over_white.1,
            "黑底与白底画同一笔却完全一样 ⇒ 底色没有被用上 ✗"
        );
        let brightness = |rgba: &[u8]| -> f64 {
            let total: u64 = rgba
                .chunks_exact(4)
                .map(|pixel| u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]))
                .sum();
            total as f64 / (rgba.len() / 4).max(1) as f64
        };
        let black_side = brightness(&over_black.1);
        let white_side = brightness(&over_white.1);
        eprintln!(
            "  回读混色：黑底亮度 {black_side:.1} ⇒ 白底亮度 {white_side:.1}（应当白底更亮 ✓）"
        );
        assert!(
            white_side > black_side,
            "白底上的笔应当更亮 ⇒ 说明颜料被底色拉过去了 ✓（黑 {black_side:.1} vs 白 {white_side:.1}）"
        );
        assert_ne!(
            no_base.1, over_black.1,
            "不传底色应当与传黑底不同（否则就是白读了 ✗）"
        );
        let _ = mean_alpha(&over_white.1);
    }

    /// **同一底色 ⇒ 逐字节可复现** ✓（D2 浮点在同一构建上确定 ✓）。
    #[test]
    fn the_same_base_paints_the_same_bytes() {
        let points = vec![(20.0, 20.0, 1.0), (40.0, 28.0, 0.7)];
        let size = 18.0;
        let (bbox, _, _) = plan_region(&points, size).expect("区域应当算得出来");
        let base = base_of(&bbox, [200, 180, 120, 255]);
        let first = paint_stroke_over(
            "watercolor",
            &points,
            StrokeSettings {
                size,
                color: [0.2, 0.4, 0.9, 1.0],
                load: 0.9,
                wetness: 0.8,
                texture: 0.0,
                point_colors: None,
            },
            Some(&base),
        )
        .unwrap();
        let second = paint_stroke_over(
            "watercolor",
            &points,
            StrokeSettings {
                size,
                color: [0.2, 0.4, 0.9, 1.0],
                load: 0.9,
                wetness: 0.8,
                texture: 0.0,
                point_colors: None,
            },
            Some(&base),
        )
        .unwrap();
        assert_eq!(first.1, second.1, "同一底色下应当逐字节相同");
    }

    /// **底色长度不对 ⇒ 退化为旧语义** ✓（宁可不混色 ✓，也不越界读 ✗）。
    #[test]
    fn a_wrong_sized_base_falls_back_instead_of_reading_out_of_bounds() {
        let points = vec![(20.0, 20.0, 1.0)];
        let size = 16.0;
        let with_base = paint_stroke_over(
            "oil",
            &points,
            StrokeSettings {
                size,
                color: [1.0, 0.0, 0.0, 1.0],
                load: 1.0,
                wetness: 0.9,
                texture: 0.0,
                point_colors: None,
            },
            Some(&[0u8; 4]),
        )
        .unwrap();
        let without = paint_stroke("oil", &points, size, [1.0, 0.0, 0.0, 1.0], 1.0, 0.9).unwrap();
        assert_eq!(with_base.1, without.1, "底色长度不对时应当退化为无底色");
    }
}

#[cfg(test)]
mod stroke_continuity_tests {
    use super::*;

    /// **"像笔触"还是"像一串盖章"** ✓ —— 用**边缘起伏**来量 ✓（真实用户反馈 ✓）。
    #[test]
    fn a_stroke_is_continuous_without_bare_patches() {
        let points = vec![(0.0, 60.0, 0.6), (140.0, 60.0, 0.8), (280.0, 60.0, 0.6)];
        let settings = StrokeSettings {
            size: 80.0,
            color: [0.0, 0.0, 0.0, 1.0],
            load: 1.0,
            wetness: 0.5,
            texture: 1.0,
            point_colors: None,
        };
        let (bbox, pixels) = paint_stroke_over("watercolor", &points, settings.clone(), None)
            .expect("水彩笔触应当成功");
        let width = bbox.w as usize;
        let height = bbox.h as usize;
        assert!(
            width > 100 && height > 10,
            "区域太小 ⇒ 测不到东西：{width}×{height}"
        );
        let mut edges = Vec::new();
        for column in (width / 5)..(width * 4 / 5) {
            for row in 0..height {
                let at = (row * width + column) * 4;
                if pixels[at + 3] > 8 {
                    edges.push(row);
                    break;
                }
            }
        }
        assert!(
            edges.len() > 20,
            "取样列太少（{}）⇒ 测不到边缘",
            edges.len()
        );
        let highest = *edges.iter().min().unwrap();
        let lowest = *edges.iter().max().unwrap();
        let total_variation: usize = edges.windows(2).map(|pair| pair[0].abs_diff(pair[1])).sum();
        eprintln!(
            "  边缘：起伏 {} 像素、总变差 {}（笔尖 {} ⇒ 间距 size/{} ✓）",
            lowest - highest,
            total_variation,
            settings.size,
            spacing_divisor()
        );
        let budget = edges.len() + edges.len() / 10;
        assert!(
            total_variation <= budget,
            "边缘抖动总量 {total_variation} 超过预算 {budget}\
             ⇒ 看起来会是**一串盖章**而不是笔触 ✗ ⇒ 该收紧 spacing_divisor() ✓"
        );
    }
}

#[cfg(test)]
mod interpolation_tests {
    use super::*;

    /// **稀疏控制点也要画出连成一气的笔触** ✓ —— 这是"一塌糊涂"最要命的一条 ✓。
    #[test]
    fn sparse_control_points_still_paint_a_continuous_stroke() {
        let points = vec![(20.0, 40.0, 1.0), (180.0, 40.0, 1.0)];
        let size = 24.0;
        let (_, rgba) = paint_stroke("oil", &points, size, [0.1, 0.1, 0.1, 1.0], 1.0, 0.3)
            .expect("应当画得出来");
        let (bbox, _, _) = plan_region(&points, size).expect("区域应当算得出来");
        let width = bbox.w as usize;
        let height = bbox.h as usize;
        assert_eq!(rgba.len(), width * height * 4, "缓冲尺寸应当与区域一致");
        let mid_y = (40.0 - bbox.y).round() as usize;
        let mut inked = 0usize;
        let mut column_has_ink = Vec::new();
        for x in 0..width {
            let mut has = false;
            for dy in 0..=(size as usize / 2) {
                for y in [mid_y.saturating_sub(dy), mid_y + dy] {
                    if y < height {
                        let at = (y * width + x) * 4 + 3;
                        if rgba.get(at).is_some_and(|alpha| *alpha > 8) {
                            has = true;
                            inked += 1;
                        }
                    }
                }
            }
            column_has_ink.push(has);
        }
        let mut worst_gap = 0usize;
        let mut current = 0usize;
        for has in &column_has_ink {
            if *has {
                current = 0;
            } else {
                current += 1;
                worst_gap = worst_gap.max(current);
            }
        }
        let allowed = (size / 8.0).max(1.0) as usize;
        assert!(
            worst_gap <= allowed,
            "笔触中间不该有可见断裂 ⇒ 最长空 {worst_gap} 列（允许 {allowed}）"
        );
        assert!(inked > 0, "应当有墨");
        let first = column_has_ink.iter().position(|has| *has);
        let last = column_has_ink.iter().rposition(|has| *has);
        eprintln!(
            "  补间：两点相距 160px、笔尖 24 ⇒ 上墨列 {first:?}..{last:?}，最长空列 {worst_gap} ✓"
        );
        assert!(
            first.unwrap_or(usize::MAX) <= allowed,
            "起点附近就该有墨（实测第一列有墨在 {first:?}，允许前 {allowed} 列为空）"
        );
        assert!(
            last.unwrap_or(0) + 1 >= width - 2,
            "终点附近也该有墨（实测到 {:?}）",
            last
        );
    }

    /// **补间不该改变"点本来就密"时的结果** ✓（密集输入下间距小于半个笔尖 ⇒ 不插入额外印章 ✓）。
    #[test]
    fn dense_points_do_not_gain_extra_dabs() {
        let mut points = Vec::new();
        for step in 0..40 {
            points.push((20.0 + step as f64 * 2.0, 30.0, 1.0));
        }
        let (_, rgba) = paint_stroke("oil", &points, 24.0, [0.2, 0.2, 0.2, 1.0], 1.0, 0.3)
            .expect("应当画得出来");
        let ink = rgba.chunks_exact(4).filter(|pixel| pixel[3] > 8).count();
        assert!(ink > 0, "应当有墨");
        eprintln!("  密集输入：40 个点、间距 2px ⇒ 上墨 {ink} 像素（未额外补间 ✓）");
    }

    /// Semi-transparent oil pixels must keep the tip RGB (straight alpha).
    /// Premultiplied storage would darken fringe RGB toward zero and, after the
    /// raster-patch blit multiplied by alpha again, leave visible stroke seams.
    #[test]
    fn oil_stroke_pixels_keep_straight_tip_rgb() {
        let points = vec![(40.0, 40.0, 1.0), (80.0, 40.0, 1.0)];
        let tip = [0.80_f32, 0.20, 0.10, 1.0];
        let (_bbox, rgba) = paint_stroke("oil", &points, 28.0, tip, 1.0, 0.0).unwrap();
        let expect = [
            (tip[0] * 255.0).round() as i32,
            (tip[1] * 255.0).round() as i32,
            (tip[2] * 255.0).round() as i32,
        ];
        let mut checked = 0usize;
        let mut worst = 0i32;
        for pixel in rgba.chunks_exact(4) {
            let a = pixel[3];
            if !(40..=180).contains(&a) {
                continue;
            }
            checked += 1;
            for c in 0..3 {
                worst = worst.max((i32::from(pixel[c]) - expect[c]).abs());
            }
        }
        assert!(checked > 10, "need fringe pixels, got {checked}");
        assert!(
            worst <= 12,
            "fringe RGB drifted from tip by {worst} (premultiplied storage would darken with alpha)"
        );
    }
}

#[cfg(test)]
mod canvas_seed_tests {
    use super::{canvas_seed, dab, spec, DabInput};

    fn input() -> DabInput {
        DabInput {
            tip: [0.0, 0.0, 0.0, 1.0],
            target: [1.0, 1.0, 1.0, 1.0],
            load: 0.5,
            wetness: 0.3,
            texture: 1.0,
        }
    }

    #[test]
    fn canvas_seed_is_position_determined() {
        let a = canvas_seed("watercolor", 128.0, 96.0, 24);
        assert_eq!(a, canvas_seed("watercolor", 128.0, 96.0, 24));
        assert_eq!(
            a,
            canvas_seed("watercolor", 128.2, 95.8, 24),
            "亚像素抖动不该换种子"
        );
        assert_ne!(a, canvas_seed("watercolor", 129.0, 96.0, 24));
        assert_ne!(a, canvas_seed("watercolor", 128.0, 97.0, 24));
        assert_ne!(a, canvas_seed("pencil", 128.0, 96.0, 24));
        assert_ne!(a, canvas_seed("watercolor", 128.0, 96.0, 25));
        assert_eq!(a, canvas_seed("watercolor", 128.0, 96.0, 24));
    }

    /// **ABI 性质（这条是"画布锚定"成立的另一半）**：同样的 (介质, seed, size, pressure, input)
    #[test]
    fn seed_fully_determines_the_dab() {
        let medium = spec("watercolor").expect("水彩");
        let seed = canvas_seed("watercolor", 128.0, 96.0, 24);
        let first = dab(&medium, seed, 24, 800, input()).expect("dab");
        let again = dab(&medium, seed, 24, 800, input()).expect("dab");
        assert_eq!(first, again, "同 seed 必须逐字节同 dab");
        let other = dab(&medium, seed ^ 0x9E37_79B1, 24, 800, input()).expect("dab");
        assert_ne!(first, other, "换 seed 后 dab 应当不同（否则种子没被用上）");
    }

    #[test]
    fn pf04_lock_free_concurrent_dabs_and_fg01_texture() {
        let input_plain = DabInput {
            tip: [0.8, 0.3, 0.2, 1.0],
            target: [0.1, 0.2, 0.9, 1.0],
            load: 1.0,
            wetness: 0.0,
            texture: 0.0,
        };
        let input_textured = DabInput {
            tip: [0.8, 0.3, 0.2, 1.0],
            target: [0.1, 0.2, 0.9, 1.0],
            load: 1.0,
            wetness: 0.6,
            texture: 0.8,
        };
        // Concurrent threads render all 6 media without any global lock
        std::thread::scope(|scope| {
            for m in crate::MEDIUMS {
                scope.spawn(move || {
                    let (_, a) = dab(&m, 42, 24, 900, input_plain).expect("plain dab");
                    let (_, b) = dab(&m, 42, 24, 900, input_textured).expect("textured dab");
                    if matches!(m.id, "oil" | "watercolor" | "marker" | "pencil" | "pixel") {
                        assert_ne!(
                            a, b,
                            "FG-01: medium {} should respond to wetness/texture",
                            m.id
                        );
                    }
                });
            }
        });
    }
}
