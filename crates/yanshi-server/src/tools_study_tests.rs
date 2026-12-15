#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造纯色 RGBA 图与矩形掩膜（掩膜内像素涂给定色，背景纯白）。
    fn rect_fixture(
        w: usize,
        h: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        color: [u8; 3],
    ) -> (Vec<u8>, Vec<bool>) {
        let mut rgba = vec![255u8; w * h * 4];
        let mut mask = vec![false; w * h];
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = y * w + x;
                mask[i] = true;
                rgba[i * 4] = color[0];
                rgba[i * 4 + 1] = color[1];
                rgba[i * 4 + 2] = color[2];
                rgba[i * 4 + 3] = 255;
            }
        }
        (rgba, mask)
    }

    #[test]
    fn edt_matches_bruteforce_on_small_grid() {
        let (w, h) = (7, 5);
        let mut mask = vec![false; w * h];
        mask[w + 1] = true;
        mask[w + 2] = true;
        mask[3 * w + 5] = true;
        let dist = euclidean_distance_transform(&mask, w, h);
        for y in 0..h {
            for x in 0..w {
                let mut best = f32::INFINITY;
                for by in 0..h {
                    for bx in 0..w {
                        if !mask[by * w + bx] {
                            let d = (((x as f32 - bx as f32).powi(2)
                                + (y as f32 - by as f32).powi(2))
                            .sqrt())
                            .min(best);
                            best = d;
                        }
                    }
                }
                let got = dist[y * w + x];
                assert!(
                    (got - best).abs() < 1e-3,
                    "EDT 在 ({x},{y}) 为 {got}，暴力解为 {best}"
                );
            }
        }
    }

    #[test]
    fn rect_bar_skeleton_is_midline_with_half_height_radius() {
        let (w, h) = (100, 80);
        let (rgba, mask) = rect_fixture(w, h, 10, 30, 89, 49, [40, 90, 160]);
        let out = trace_region(&rgba, w, h, &mask, 2, 2.0, 25).expect("横条应提得出骨架");
        assert!(!out.diameter_points.is_empty());
        let mid_y: f32 = out
            .diameter_points
            .iter()
            .map(|&(_, y)| y as f32)
            .sum::<f32>()
            / out.diameter_points.len() as f32;
        assert!(
            (mid_y - 39.5).abs() <= 1.5,
            "横条中轴 y 均值 {mid_y}，期望 39.5±1.5"
        );
        let max_r = out.diameter_radii.iter().fold(0.0f32, |a, &b| a.max(b));
        assert!(
            (max_r - 10.0).abs() <= 1.5,
            "横条最大半径 {max_r}，期望 10±1.5"
        );
        assert_eq!(out.mean_color, [40, 90, 160]);
        assert_eq!(out.bbox, [10, 30, 89, 49]);
    }

    #[test]
    fn disk_skeleton_degenerates_to_no_path() {
        let (w, h) = (100, 100);
        let mut rgba = vec![255u8; w * h * 4];
        let mut mask = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - 50.0;
                let dy = y as f32 - 50.0;
                if dx * dx + dy * dy <= 20.0 * 20.0 {
                    let i = y * w + x;
                    mask[i] = true;
                    rgba[i * 4] = 200;
                    rgba[i * 4 + 1] = 30;
                    rgba[i * 4 + 2] = 30;
                    rgba[i * 4 + 3] = 255;
                }
            }
        }
        assert!(
            trace_region(&rgba, w, h, &mask, 2, 2.0, 25).is_none(),
            "圆盘骨架退化时应返回 None（调用方报 err），而不是编造路径"
        );
    }

    #[test]
    fn tiered_rdp_fine_keeps_bend_coarse_drops_it() {
        let pts: Vec<(usize, usize)> = vec![(0, 0), (50, 10), (100, 0)];
        let fine = rdp_simplify_indices(&pts, 2.0);
        assert_eq!(fine.len(), 3, "细层应保留弯折点");
        let coarse = rdp_simplify_indices(&pts, 24.5);
        assert_eq!(coarse.len(), 2, "粗层应只留首尾（block-in）");
    }

    #[test]
    fn polygon_fill_uses_pixel_centers() {
        let polygon = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let mask = fill_polygon(&polygon, 20, 20);
        assert_eq!(mask.iter().filter(|&&b| b).count(), 100);
        assert!(mask[5 * 20 + 5]);
        assert!(!mask[15 * 20 + 15]);
        assert!(fill_polygon(&[(0.0, 0.0), (5.0, 0.0)], 20, 20)
            .iter()
            .all(|&b| !b));
    }

    #[test]
    fn largest_component_drops_small_fragments() {
        let (w, h) = (40, 40);
        let mut mask = vec![false; w * h];
        for y in 5..25 {
            for x in 5..25 {
                mask[y * w + x] = true;
            }
        }
        mask[35 * w + 35] = true;
        mask[35 * w + 36] = true;
        mask[36 * w + 35] = true;
        mask[36 * w + 36] = true;
        let cc = largest_connected_component(&mask, w, h);
        assert_eq!(cc.iter().filter(|&&b| b).count(), 400);
        assert!(!cc[35 * w + 35]);
    }

    #[test]
    fn mask_from_rgba_rule() {
        let rgba: Vec<u8> = vec![
            255, 255, 255, 255, // 白不透明 → 入
            0, 0, 0, 255, // 纯黑不透明 → 不入
            255, 255, 255, 0, // 白全透明 → 不入
            200, 30, 30, 200, // 彩色半透明 → 入
        ];
        let mask = mask_from_rgba(&rgba, 4, 1);
        assert_eq!(mask, vec![true, false, false, true]);
    }

    #[test]
    fn registry_two_way_study_gating() {
        let core = ToolRegistry::with_profiles(&[Profile::Core]);
        assert!(
            core.get("reference_trace_region").is_none(),
            "Core 组成里不应出现 reference_trace_region"
        );
        let study = ToolRegistry::with_profiles(&[Profile::Study]);
        let spec = study
            .get("reference_trace_region")
            .expect("Study 组成里应出现 reference_trace_region");
        assert!(!spec.mutating, "reference_trace_region 必须是只读工具");
        let all = ToolRegistry::with_profiles(&Profile::ALL);
        assert!(
            all.get("reference_trace_region").is_some(),
            "ALL 全集里应出现 reference_trace_region"
        );
    }

    /// 最小 PGM（P5）解析：仅测试用。注释行以 `#` 起首，逐一跳过。
    fn parse_pgm_p5(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
        let mut pos = 0usize;
        let next_token = |pos: &mut usize| -> Option<String> {
            while *pos < bytes.len() {
                if bytes[*pos] == b'#' {
                    while *pos < bytes.len() && bytes[*pos] != b'\n' {
                        *pos += 1;
                    }
                } else if (bytes[*pos] as char).is_whitespace() {
                    *pos += 1;
                } else {
                    break;
                }
            }
            let start = *pos;
            while *pos < bytes.len() && !(bytes[*pos] as char).is_whitespace() {
                *pos += 1;
            }
            if start == *pos {
                None
            } else {
                Some(String::from_utf8_lossy(&bytes[start..*pos]).into_owned())
            }
        };
        if next_token(&mut pos).as_deref() != Some("P5") {
            return None;
        }
        let w: usize = next_token(&mut pos)?.parse().ok()?;
        let h: usize = next_token(&mut pos)?.parse().ok()?;
        let maxval: usize = next_token(&mut pos)?.parse().ok()?;
        if maxval != 255 {
            return None;
        }
        pos += 1; // maxval 后恰一个空白分隔符
        let pixels = bytes.get(pos..pos + w * h)?.to_vec();
        Some((w, h, pixels))
    }

    #[test]
    fn trunk_regression_against_validated_revision() {
        let dir = match std::env::var("YANSHI_STUDY_TRUNK_DIR") {
            Ok(d) => d,
            Err(_) => {
                eprintln!("跳过 trunk 回归：未设 YANSHI_STUDY_TRUNK_DIR");
                return;
            }
        };
        let crop_path = format!("{dir}/trunk_crop.png");
        let mask_path = format!("{dir}/trunk_mask.pgm");
        let crop_bytes = match std::fs::read(&crop_path) {
            Ok(b) => b,
            Err(_) => {
                eprintln!("跳过 trunk 回归：读不到 {crop_path}");
                return;
            }
        };
        let mask_bytes = match std::fs::read(&mask_path) {
            Ok(b) => b,
            Err(_) => {
                eprintln!("跳过 trunk 回归：读不到 {mask_path}");
                return;
            }
        };
        let (cw, ch, crop_rgba) =
            yanshi_render::png::decode_png(&crop_bytes).expect("trunk_crop.png 应可解码");
        let (mw, mh, mask_gray) = parse_pgm_p5(&mask_bytes).expect("trunk_mask.pgm 应为 P5");
        assert_eq!((mw, mh), (cw as usize, ch as usize));
        let mask: Vec<bool> = mask_gray.iter().map(|&v| v > 0).collect();
        let out = trace_region(&crop_rgba, cw as usize, ch as usize, &mask, 2, 2.0, 25)
            .expect("柏树干段应提得出骨架");
        eprintln!(
            "trunk 实测：base_radius={:.2} mean_srgb={:?} 直径路径={}点 field_angle={:.1}° diameter_angle={:.1}°",
            out.base_radius,
            out.mean_color,
            out.diameter_points.len(),
            out.field_angle_deg,
            out.diameter_angle_deg
        );
        assert!(
            (159.0..=163.0).contains(&out.base_radius),
            "base_radius {}，期望落在 159–163",
            out.base_radius
        );
        assert_eq!(out.mean_color, [119, 106, 54]);
        assert!(
            (1000..=1300).contains(&out.diameter_points.len()),
            "直径路径 {} 点，期望 1000–1300（修订版 1158 点）",
            out.diameter_points.len()
        );
        let rev_path = format!("{dir}/rev_trunk_rawpath.json");
        if let Ok(rev_bytes) = std::fs::read(&rev_path) {
            let rev: Value =
                serde_json::from_slice(&rev_bytes).expect("rev_trunk_rawpath.json 应可解析");
            let rev_pts: Vec<(f64, f64)> = rev
                .as_array()
                .expect("原始主干应为数组")
                .iter()
                .filter_map(|p| {
                    let a = p.as_array()?;
                    Some((a[0].as_f64()?, a[1].as_f64()?))
                })
                .collect();
            assert!(!rev_pts.is_empty());
            let mut max_nearest = 0.0f64;
            for &(x, y) in &out.diameter_points {
                let mut best = f64::INFINITY;
                for &(rx, ry) in &rev_pts {
                    let d = ((x as f64 - rx).powi(2) + (y as f64 - ry).powi(2)).sqrt();
                    if d < best {
                        best = d;
                    }
                }
                if best > max_nearest {
                    max_nearest = best;
                }
            }
            eprintln!("trunk 回归：与修订版主干的最大最近距离 {max_nearest:.3}px");
            assert!(
                max_nearest <= 1.0,
                "直径路径偏离修订版主干 {max_nearest:.3}px，超过 1px"
            );
        }
    }
}
