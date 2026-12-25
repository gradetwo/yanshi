#![allow(clippy::needless_range_loop)]
use super::*;

mod broken_bridge_tests {
    use super::*;

    fn mk_pt(x: f32, y: f32, t: f32) -> PlannedStrokePoint {
        PlannedStrokePoint {
            x,
            y,
            z: 0.0,
            pressure: 0.72,
            speed_px_s: 120.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            dwell_ms: 0.0,
            time_ms: t,
            roll_deg: 0.0,
            width_scale: None,
            width_left: None,
            width_right: None,
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        }
    }

    fn mk_stroke(pts: Vec<PlannedStrokePoint>) -> PlannedStroke {
        let mut st = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "一".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters[0]
            .strokes[0]
            .clone();
        st.brush_size_px = 8.0;
        st.points = pts;
        st
    }

    #[test]
    fn bridge_broken_strokes_merges_split_segments_on_same_prior() {
        let prior = vec![mk_stroke(vec![
            mk_pt(20.0, 64.0, 0.0),
            mk_pt(64.0, 64.0, 20.0),
            mk_pt(108.0, 64.0, 40.0),
        ])];
        // 模拟风化断口把一根横画劈成左右两段（右段还带反向）
        let mut strokes = vec![
            mk_stroke(vec![
                mk_pt(22.0, 63.5, 0.0),
                mk_pt(40.0, 64.2, 10.0),
                mk_pt(54.0, 64.0, 20.0),
            ]),
            mk_stroke(vec![
                mk_pt(106.0, 64.3, 30.0),
                mk_pt(88.0, 63.8, 40.0),
                mk_pt(70.0, 64.1, 50.0),
            ]),
        ];
        let merged = bridge_broken_strokes_by_prior(&mut strokes, &prior, "kaishu", 128.0);
        assert_eq!(merged, 1, "expected 1 broken-stroke merge");
        assert_eq!(strokes.len(), 1, "two split halves should become 1 stroke");
        let pts = &strokes[0].points;
        assert!(pts.first().unwrap().x < 30.0);
        assert!(pts.last().unwrap().x > 100.0);
    }

    #[test]
    fn multi_col_vertical_rubbing_segments_uneven_stone_cleanly() {
        let (w, h) = (280usize, 280usize);
        let mut rgba = vec![255u8; w * h * 4];
        // Uneven dark stone gradient (30..74) with 2 columns x 2 bright carved blocks + bottom-left red seal
        for y in 0..h {
            for x in 0..w {
                let off = (y * w + x) * 4;
                let stone =
                    (30.0 + (x as f32 / w as f32) * 26.0 + (y as f32 / h as f32) * 18.0) as u8;
                rgba[off] = stone;
                rgba[off + 1] = stone;
                rgba[off + 2] = stone.saturating_sub(2);
                rgba[off + 3] = 255;
            }
        }
        // 4 sparse carved character strokes in 2 columns (right col: x=175..245, left col: x=45..115)
        for &(bx, by) in &[(175usize, 35usize), (175, 160), (45, 35), (45, 160)] {
            for dy in 0..76 {
                for dx in 0..64 {
                    if dy < 6 || (35..40).contains(&dy) || !(6..=57).contains(&dx) {
                        let off = ((by + dy) * w + (bx + dx)) * 4;
                        rgba[off] = 232;
                        rgba[off + 1] = 232;
                        rgba[off + 2] = 228;
                    }
                }
            }
        }
        // Red seal in bottom-left margin
        for y in 248..272 {
            for x in 8..32 {
                let off = (y * w + x) * 4;
                rgba[off] = 200;
                rgba[off + 1] = 32;
                rgba[off + 2] = 28;
            }
        }
        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        assert!(plate.is_rubbing_inverted);
        assert!(plate.seal_pixels_removed >= 400);
        // Bottom-right illuminated blank stone must not leak as false ink
        let mut corner_ink = 0.0f32;
        for y in 250..278 {
            for x in 250..278 {
                corner_ink += plate.ink_map[y * w + x];
            }
        }
        assert!(
            corner_ink / (28.0 * 28.0) < 0.02,
            "illuminated dark stone corner leaked as ink: {}",
            corner_ink / (28.0 * 28.0)
        );
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 4);
        assert_eq!(
            boxes.len(),
            4,
            "expected 4 char boxes across 2 columns, got {:?}",
            boxes
        );
        assert_eq!(boxes[0].col, 0);
        assert_eq!(boxes[1].col, 0);
        assert_eq!(boxes[2].col, 1);
        assert_eq!(boxes[3].col, 1);
        for b in &boxes {
            assert!(b.w < 150 && b.h < 150, "box over-expanded: {:?}", b);
        }
    }

    #[test]
    fn horizontal_multi_row_ltr_and_rtl_dp_segmentation() {
        let (w, h) = (360usize, 240usize);
        let mut rgba = vec![240u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 240;
            px[1] = 234;
            px[2] = 220;
            px[3] = 255;
        }
        let stamp_box = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 22;
                    buf[o + 1] = 20;
                    buf[o + 2] = 18;
                }
            }
        };
        stamp_box(&mut rgba, 40, 30, 60, 64);
        stamp_box(&mut rgba, 145, 30, 60, 64);
        stamp_box(&mut rgba, 205, 58, 45, 4);
        stamp_box(&mut rgba, 250, 30, 60, 64);
        stamp_box(&mut rgba, 40, 140, 60, 64);
        stamp_box(&mut rgba, 145, 140, 60, 64);
        stamp_box(&mut rgba, 250, 140, 60, 64);

        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        let ltr = segment_plate_characters(&plate, "horizontal_ltr", 6);
        assert_eq!(
            ltr.len(),
            6,
            "2x3 bridged horizontal_ltr should split into 6 boxes"
        );
        assert!(ltr[0].x < ltr[1].x && ltr[1].x < ltr[2].x);
        assert!(ltr[3].y > ltr[0].y && ltr[3].x < ltr[4].x && ltr[4].x < ltr[5].x);

        let rtl = segment_plate_characters(&plate, "horizontal_rtl", 6);
        assert_eq!(
            rtl.len(),
            6,
            "2x3 bridged horizontal_rtl should split into 6 boxes"
        );
        assert!(rtl[0].x > rtl[1].x && rtl[1].x > rtl[2].x);
        assert!(rtl[3].y > rtl[0].y && rtl[3].x > rtl[4].x && rtl[4].x > rtl[5].x);
    }

    #[test]
    fn uneven_vertical_columns_preserve_single_stroke_colophon() {
        let (w, h) = (360usize, 360usize);
        let mut rgba = vec![240u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 240;
            px[1] = 234;
            px[2] = 220;
            px[3] = 255;
        }
        let stamp_box = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 20;
                    buf[o + 1] = 18;
                    buf[o + 2] = 16;
                }
            }
        };
        stamp_box(&mut rgba, 260, 30, 60, 72);
        stamp_box(&mut rgba, 260, 140, 60, 72);
        stamp_box(&mut rgba, 260, 250, 60, 72);
        stamp_box(&mut rgba, 150, 30, 60, 72);
        stamp_box(&mut rgba, 150, 140, 60, 72);
        stamp_box(&mut rgba, 40, 64, 62, 8);

        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 6);
        assert_eq!(
            boxes.len(),
            6,
            "3-2-1 uneven vertical scroll must preserve single-stroke colophon"
        );
        assert_eq!(boxes[0].col, 0);
        assert_eq!(boxes[2].col, 0);
        assert_eq!(boxes[3].col, 1);
        assert_eq!(boxes[4].col, 1);
        assert_eq!(boxes[5].col, 2);
        assert!(
            boxes[5].x < 80,
            "colophon '一' should be on the leftmost column"
        );
    }

    #[test]
    fn preprocess_suppresses_heavy_vignette_and_vertical_book_crease() {
        let (w, h) = (320usize, 360usize);
        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let nx = (x as f32 / w as f32 - 0.5) * 2.0;
                let ny = (y as f32 / h as f32 - 0.5) * 2.0;
                let vig = ((nx * nx + ny * ny) * 44.0).min(86.0);
                let dx_fold = (x as f32 - 160.0) / 14.0;
                let fold = 58.0 * (-dx_fold * dx_fold).exp();
                let drop = vig + fold;
                let o = (y * w + x) * 4;
                rgba[o] = (238.0 - drop).clamp(90.0, 245.0) as u8;
                rgba[o + 1] = (230.0 - drop).clamp(85.0, 240.0) as u8;
                rgba[o + 2] = (212.0 - drop).clamp(76.0, 225.0) as u8;
                rgba[o + 3] = 255;
            }
        }
        let stamp = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 18;
                    buf[o + 1] = 16;
                    buf[o + 2] = 14;
                }
            }
        };
        for &cy in &[40usize, 150, 260] {
            stamp(&mut rgba, 215, cy, 56, 64);
            stamp(&mut rgba, 48, cy, 56, 64);
        }

        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        // 书缝中心（x=160）与四角暗区不得产生假墨列
        let mean_crease_ink: f32 =
            (0..h).map(|y| plate.ink_map[y * w + 160]).sum::<f32>() / h as f32;
        assert!(
            mean_crease_ink < 0.08,
            "vertical book-gutter fold crease leaked high mean ink: {mean_crease_ink:.4}"
        );
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 6);
        assert_eq!(
            boxes.len(),
            6,
            "2x3 scroll with crease and vignette should yield 6 boxes"
        );
        assert!(
            boxes.iter().all(|b| b.col <= 1),
            "crease must not become a fake 3rd column"
        );
    }

    #[test]
    fn deskew_recovers_ten_degree_tilted_two_column_scroll() {
        let (w, h) = (300usize, 520usize);
        let mut straight = vec![255u8; w * h * 4];
        for px in straight.chunks_exact_mut(4) {
            px[0] = 238;
            px[1] = 232;
            px[2] = 216;
            px[3] = 255;
        }
        let stamp = |buf: &mut [u8], x0: usize, y0: usize, bw: usize, bh: usize| {
            for y in y0..(y0 + bh).min(h) {
                for x in x0..(x0 + bw).min(w) {
                    let o = (y * w + x) * 4;
                    buf[o] = 18;
                    buf[o + 1] = 16;
                    buf[o + 2] = 14;
                }
            }
        };
        for &cy in &[55usize, 145, 235, 325, 415] {
            stamp(&mut straight, 172, cy, 50, 56);
            stamp(&mut straight, 82, cy, 50, 56);
        }
        // 旋转 +10° 使两列在原图 X 投影上完全叠合
        let rad = 10.0f32.to_radians();
        let (c, sn) = (rad.cos(), rad.sin());
        let (cx, cy) = ((w as f32 - 1.0) * 0.5, (h as f32 - 1.0) * 0.5);
        let mut tilted = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let sx = dx * c + dy * sn + cx;
                let sy = -dx * sn + dy * c + cy;
                let o = (y * w + x) * 4;
                if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f32 || sy >= (h - 1) as f32 {
                    tilted[o] = 238;
                    tilted[o + 1] = 232;
                    tilted[o + 2] = 216;
                    tilted[o + 3] = 255;
                } else {
                    let si = (sy.round() as usize * w + sx.round() as usize) * 4;
                    tilted[o..o + 4].copy_from_slice(&straight[si..si + 4]);
                }
            }
        }

        let plate = preprocess_calligraphy_plate(&tilted, w as u32, h as u32);
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 10);
        assert_eq!(
            boxes.len(),
            10,
            "10-deg tilted 2x5 scroll should deskew and segment into 10 boxes"
        );
        let col0 = boxes.iter().filter(|b| b.col == 0).count();
        let col1 = boxes.iter().filter(|b| b.col == 1).count();
        assert_eq!(
            (col0, col1),
            (5, 5),
            "deskewed scroll should yield 5 chars per column"
        );
    }

    #[test]
    fn zhuanshu_enforces_blunt_round_ends_and_lishu_preserves_yanwei_flare() {
        let ws = 128usize;
        // 1) 小篆：合成带尖细末梢噪声的横画，验证 snap_stroke_tips_9ray 与 profile_stroke_asymmetric_widths 强制藏锋圆收且端宽不塌缩
        let mut zh_ink = vec![0.0f32; ws * ws];
        for y in 58..=68 {
            for x in 24..=100 {
                let half_h = if x > 94 { 1.4f32 } else { 4.2f32 };
                if (y as f32 - 63.0).abs() <= half_h {
                    zh_ink[y * ws + x] = 0.90;
                }
            }
        }
        let mk_pts = |xs: &[f32]| -> Vec<PlannedStrokePoint> {
            xs.iter()
                .enumerate()
                .map(|(i, &x)| PlannedStrokePoint {
                    x,
                    y: 63.0,
                    z: 0.3,
                    pressure: 0.72,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    roll_deg: 0.0,
                    speed_px_s: 200.0,
                    dwell_ms: 8.0,
                    time_ms: i as f32 * 12.0,
                    width_scale: Some(1.0),
                    width_left: None,
                    width_right: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    tilt_angle_deg: None,
                })
                .collect()
        };
        let mk_stroke = |brush_size_px: f32, entry: &str, exit: &str, xs: &[f32]| PlannedStroke {
            stroke_index: 0,
            kind: StrokeKind::Heng,
            is_primary: true,
            component_slot: 255,
            entry_style: entry.into(),
            exit_style: exit.into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "round".into(),
            brush_size_px,
            qiansi_from_prev: false,
            duration_ms: 120.0,
            recommended_pressure_curve: "test".into(),
            recommended_speed_curve: "test".into(),
            points: mk_pts(xs),
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Airborne,
            key_actions: Vec::new(),
        };
        let mut zh_strokes = vec![mk_stroke(
            10.0,
            "lufeng",
            "chufeng",
            &[26.0, 38.0, 50.0, 62.0, 74.0, 86.0, 96.0],
        )];
        snap_stroke_tips_9ray(&mut zh_strokes, &zh_ink, ws, 0.85, "zhuanshu");
        profile_stroke_asymmetric_widths(&mut zh_strokes, &zh_ink, ws, 0.85, "zhuanshu");
        assert_eq!(zh_strokes[0].entry_style, "cangfeng");
        assert_eq!(zh_strokes[0].exit_style, "zhuan_round");
        let end_pt = zh_strokes[0].points.last().unwrap();
        assert!(
            end_pt.width_left.unwrap_or(0.0) >= 2.5 && end_pt.width_right.unwrap_or(0.0) >= 2.5,
            "zhuanshu end width should remain blunt, got wl={:?} wr={:?}",
            end_pt.width_left,
            end_pt.width_right
        );

        // 2) 汉隶：合成中腰细（±3px）、尾腹膨大（±7.6px，雁尾）后末端收尖（±1.2px）的波磔横画
        let mut li_ink = vec![0.0f32; ws * ws];
        for x in 20..=108 {
            let half_h = if x < 80 {
                3.0f32
            } else if x <= 98 {
                7.6f32
            } else {
                1.2f32
            };
            for y in 48..=78 {
                if (y as f32 - 63.0).abs() <= half_h {
                    li_ink[y * ws + x] = 0.90;
                }
            }
        }
        let mut li_strokes = vec![mk_stroke(
            7.5,
            "cangfeng",
            "chufeng",
            &[24.0, 36.0, 48.0, 60.0, 72.0, 84.0, 93.0, 103.0],
        )];
        profile_stroke_asymmetric_widths(&mut li_strokes, &li_ink, ws, 0.85, "lishu");
        let mid_w = li_strokes[0].points[3].width_left.unwrap_or(0.0)
            + li_strokes[0].points[3].width_right.unwrap_or(0.0);
        let flare_w = li_strokes[0].points[6].width_left.unwrap_or(0.0)
            + li_strokes[0].points[6].width_right.unwrap_or(0.0);
        assert!(
            flare_w > mid_w * 1.45,
            "lishu yanwei belly should preserve wide flare (mid={mid_w:.2}, flare={flare_w:.2})"
        );
        assert_ne!(
            li_strokes[0].exit_style, "chufeng",
            "lishu flared tail must not use early-pinching chufeng exit style"
        );
    }

    #[test]
    fn axial_tautness_junction_sealing_and_width_harmony_priors_work() {
        let mk_pt = |x: f32, y: f32, wl: Option<f32>, wr: Option<f32>| PlannedStrokePoint {
            x,
            y,
            z: 0.3,
            pressure: 0.72,
            tilt_x: 0.0,
            tilt_y: 0.0,
            roll_deg: 0.0,
            speed_px_s: 200.0,
            dwell_ms: 8.0,
            time_ms: 10.0,
            width_scale: Some(1.0),
            width_left: wl,
            width_right: wr,
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        };
        let mk_st = |pts: Vec<PlannedStrokePoint>, bs: f32| PlannedStroke {
            stroke_index: 0,
            kind: StrokeKind::Heng,
            is_primary: false,
            component_slot: 255,
            entry_style: "cangfeng".into(),
            exit_style: "huifeng".into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "round".into(),
            brush_size_px: bs,
            qiansi_from_prev: false,
            duration_ms: 100.0,
            recommended_pressure_curve: "test".into(),
            recommended_speed_curve: "test".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Airborne,
            key_actions: Vec::new(),
        };

        // 1) 抗波浪单峰弓形：S 型扭动横画应显著衰减（RMS 下降），同时端点扛肩斜率保持不变
        let mut wavy = vec![mk_st(
            vec![
                mk_pt(20.0, 64.0, None, None),
                mk_pt(36.0, 60.0, None, None),
                mk_pt(52.0, 66.0, None, None),
                mk_pt(68.0, 58.0, None, None),
                mk_pt(84.0, 64.0, None, None),
                mk_pt(100.0, 60.0, None, None),
            ],
            8.0,
        )];
        let y0_before = wavy[0].points[0].y;
        let y1_before = wavy[0].points[5].y;
        smooth_stroke_axial_tautness(&mut wavy, "kaishu", 128.0);
        assert_eq!(wavy[0].points[0].y, y0_before);
        assert_eq!(wavy[0].points[5].y, y1_before);
        // S 型中段 (index 2, 3) 应明显向连线收敛
        assert!(
            (wavy[0].points[2].y - 62.4).abs() < 2.2 && (wavy[0].points[3].y - 61.6).abs() < 2.2,
            "S-wave interior should relax toward single-arc bow: {:?}",
            wavy[0].points.iter().map(|p| p.y).collect::<Vec<_>>()
        );

        // 2) T/L 交点封口吸附：先验相接于 x=90，拟合底横短缺 3.5px 停在 x=86.5，且目标墨迹连续有墨
        let ws = 128usize;
        let mut box_ink = vec![0.0f32; ws * ws];
        for y in 86..=94 {
            for x in 36..=94 {
                box_ink[y * ws + x] = 0.88;
            }
        }
        let prior = vec![
            mk_st(
                vec![
                    mk_pt(90.0, 40.0, None, None),
                    mk_pt(90.0, 65.0, None, None),
                    mk_pt(90.0, 90.0, None, None),
                ],
                8.0,
            ),
            mk_st(
                vec![
                    mk_pt(40.0, 90.0, None, None),
                    mk_pt(65.0, 90.0, None, None),
                    mk_pt(90.0, 90.0, None, None),
                ],
                8.0,
            ),
        ];
        let mut fitted = vec![
            prior[0].clone(),
            mk_st(
                vec![
                    mk_pt(40.0, 90.0, None, None),
                    mk_pt(65.0, 90.0, None, None),
                    mk_pt(86.5, 90.0, None, None),
                ],
                8.0,
            ),
        ];
        seal_prior_junction_gaps(&mut fitted, &prior, &box_ink, ws, 0.85);
        assert!(
            fitted[1].points.last().unwrap().x >= 89.2,
            "T/L junction gap should seal toward x=90, got {}",
            fitted[1].points.last().unwrap().x
        );

        // 3) 字内跨笔宽协同：3 根正常笔（总宽 6.0）+ 1 根膨胀黑柱（总宽 18.0）应被平滑压回
        let mut harm = vec![
            mk_st(vec![mk_pt(20.0, 20.0, Some(3.0), Some(3.0))], 6.0),
            mk_st(vec![mk_pt(20.0, 40.0, Some(3.0), Some(3.0))], 6.0),
            mk_st(vec![mk_pt(20.0, 60.0, Some(3.0), Some(3.0))], 6.0),
            mk_st(vec![mk_pt(20.0, 80.0, Some(9.0), Some(9.0))], 18.0),
        ];
        harmonize_intra_char_widths(&mut harm);
        let capped = harm[3].points[0].width_left.unwrap() + harm[3].points[0].width_right.unwrap();
        assert!(
            capped < 12.5,
            "outlier bloated stroke width should be harmonized down, got {capped:.2}"
        );
    }

    #[test]
    fn context_restraint_and_box_sculpting_rules_work() {
        let plan_one = |ch: &str, script: &str| {
            plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
                text: ch.into(),
                script: script.into(),
                canvas_w: 128.0,
                canvas_h: 128.0,
                layout_mode: Some("single_char".into()),
                char_size_px: Some(96.0),
                ..Default::default()
            })
            .characters
            .into_iter()
            .next()
            .unwrap()
        };

        // 1) 盖捺克制（金/合人字头捺画不滥用燕尾） vs 主捺保留（太/大）
        for ch in ["金", "合"] {
            let c = plan_one(ch, "lishu");
            let na_strokes: Vec<_> = c
                .strokes
                .iter()
                .filter(|s| s.kind == StrokeKind::Na)
                .collect();
            assert!(!na_strokes.is_empty(), "{ch} should contain Na stroke");
            for st in na_strokes {
                assert_ne!(
                    st.exit_style, "yanwei",
                    "roof-Na in {ch} should suppress yanwei exit"
                );
            }
        }
        // 主捺字（人/之/大/太）在隶书中保留主笔雁尾（不因盖捺克制被误伤）
        let ren = plan_one("人", "lishu");
        assert!(
            ren.strokes
                .iter()
                .any(|s| s.kind == StrokeKind::Na && s.exit_style == "yanwei"),
            "hero Na in 人 should preserve yanwei exit in lishu: {:?}",
            ren.strokes
                .iter()
                .map(|s| (s.kind, s.is_primary, &s.exit_style))
                .collect::<Vec<_>>()
        );
        // 金的底主横在隶书中保留唯一雁尾（雁不双飞），同时顶部盖捺被克制
        let jin = plan_one("金", "lishu");
        assert!(
            jin.strokes
                .iter()
                .any(|s| s.kind == StrokeKind::Heng && s.exit_style == "yanwei"),
            "primary bottom Heng in 金 should preserve yanwei exit in lishu"
        );

        // 2) 悬钩上横与框内横克制（可/日不出现蚕头鼓包或燕尾）
        for ch in ["可", "日"] {
            let c = plan_one(ch, "lishu");
            let hengs: Vec<_> = c
                .strokes
                .iter()
                .filter(|s| s.kind == StrokeKind::Heng)
                .collect();
            assert!(!hengs.is_empty());
            for st in hengs {
                assert_ne!(
                    st.entry_style, "cantou",
                    "restrained Heng in {ch} should suppress cantou entry"
                );
                assert_ne!(
                    st.exit_style, "yanwei",
                    "restrained Heng in {ch} should suppress yanwei exit"
                );
            }
        }

        // 3) 瘦长方框字（白/日）高宽比校准与右折壁倒梯形内收
        for ch in ["白", "日"] {
            let c = plan_one(ch, "kaishu");
            let mut x0 = f32::INFINITY;
            let mut x1 = f32::NEG_INFINITY;
            let mut y0 = f32::INFINITY;
            let mut y1 = f32::NEG_INFINITY;
            for st in &c.strokes {
                for pt in &st.points {
                    x0 = x0.min(pt.x);
                    x1 = x1.max(pt.x);
                    y0 = y0.min(pt.y);
                    y1 = y1.max(pt.y);
                }
            }
            let ratio = (x1 - x0) / (y1 - y0).max(1.0);
            assert!(
                ratio < 0.80,
                "narrow box char {ch} should stay slender in kaishu, got w/h={ratio:.3}"
            );
        }
    }

    #[test]
    fn harvest_and_transfer_sub_character_radicals_to_unseen_chars() {
        // 构造合成高置信度拟合字「明」（slot 0 = 日，slot 1 = 月），修改左旁日呈显著右上斜势，验证收割与向未见字「晴」迁移
        let mut ming = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "明".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        // 给左旁（slot 0 = 日）赋予鲜明真迹特征（向上偏移 + 自定义起收笔势）
        for st in &mut ming.strokes {
            if st.component_slot == 0 {
                st.entry_style = "lufeng".into();
                st.exit_style = "chufeng".into();
                for pt in &mut st.points {
                    // 在局部包围盒内拉出独特左低右高弧势
                    pt.y -= (pt.x - 30.0) * 0.25;
                }
            }
        }

        let fc = FittedCharResult {
            expected_strokes: 0,
            ch: "明".into(),
            topology_source: "skeleton_prior".into(),
            crop_box: CharCropBox {
                x: 16,
                y: 16,
                w: 96,
                h: 96,
                col: 0,
                row: 0,
            },
            source_to_work: SourceToWorkAffine::default(),
            target_stats: InkImageStats {
                coverage_ratio: 0.25,
                mean_ink: 0.65,
                halo_to_core_ratio: 0.15,
                feibai_ratio: 0.02,
            },
            warm_start_metrics: FitLossMetrics {
                soft_iou: 0.80,
                ..Default::default()
            },
            post_material_metrics: FitLossMetrics {
                soft_iou: 0.82,
                ..Default::default()
            },
            final_metrics: FitLossMetrics {
                soft_iou: 0.89,
                ..Default::default()
            },
            iterations: 10,
            strokes: ming.strokes,
            target_work_ink: Vec::new(),
            warm_work_ink: Vec::new(),
            final_work_ink: Vec::new(),
        };

        let harvested = harvest_radical_prototypes(&[fc]);
        assert!(
            harvested
                .iter()
                .any(|p| p.source_char == '明' && p.component_slot == 0),
            "should harvest left radical (slot 0) from high-IoU fitted 明, got {harvested:?}"
        );

        let base_qing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        let transferred_qing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            harvested_radicals: harvested,
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        // 验证未见字「晴」的左旁（slot 0 = 日）几何确实发生迁移且继承起笔风格
        let mut max_delta = 0.0f32;
        let mut inherited_lufeng = false;
        for (a, b) in base_qing
            .strokes
            .iter()
            .zip(transferred_qing.strokes.iter())
        {
            if a.component_slot == 0 {
                if b.entry_style == "lufeng" {
                    inherited_lufeng = true;
                }
                for (pa, pb) in a.points.iter().zip(b.points.iter()) {
                    let d = ((pa.x - pb.x).powi(2) + (pa.y - pb.y).powi(2)).sqrt();
                    max_delta = max_delta.max(d);
                }
            }
        }
        assert!(
            max_delta > 0.8,
            "unseen char 晴 left radical should shift toward harvested 明 prototype, max_delta={max_delta:.3}"
        );
        assert!(
            inherited_lufeng,
            "unseen char 晴 left radical should inherit harvested lufeng entry style"
        );
    }

    #[test]
    fn radical_weight_cadence_family_match_and_library_merge_work() {
        // 1) 构造同族兼容偏旁原型（把左旁「日」的后两横标为 Dian/Ti，并赋予加粗相对笔宽 1.28）
        let proto_low = HarvestedRadicalPrototype {
            source_char: '明',
            component_slot: 0,
            structure_kind: StructureKind::LeftRight,
            stroke_kinds: vec![
                StrokeKind::Shu,
                StrokeKind::Zhe,
                StrokeKind::Dian,
                StrokeKind::Ti,
            ],
            strokes_norm: vec![
                vec![[0.10, 0.10], [0.10, 0.90]],
                vec![[0.10, 0.10], [0.90, 0.10], [0.85, 0.90]],
                vec![[0.15, 0.50], [0.82, 0.45]],
                vec![[0.15, 0.88], [0.82, 0.85]],
            ],
            entry_styles: vec!["lufeng".into(); 4],
            exit_styles: vec!["chufeng".into(); 4],
            stroke_width_ratios: vec![1.28, 1.25, 0.82, 0.82],
            aspect_ratio: 1.8,
            mean_heng_tilt_deg: 6.0,
            width_ratio: 0.34,
            source_iou: 0.81,
        };
        let mut proto_high = proto_low.clone();
        proto_high.source_char = '时';
        proto_high.source_iou = 0.91;

        // 2) 跨帖偏旁库合并应去重并保留更高 IoU 的「时」
        let merged = merge_harvested_radicals(&[&[proto_low], &[proto_high]]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source_char, '时');

        // 3) 未见字「晴」应通过同族匹配命中并继承左竖加粗笔宽韵律
        let base_qing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        let transferred = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            harvested_radicals: merged,
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();

        let base_zhe_w = base_qing
            .strokes
            .iter()
            .find(|s| s.component_slot == 0 && s.kind == StrokeKind::Zhe)
            .unwrap()
            .brush_size_px;
        let trans_zhe_w = transferred
            .strokes
            .iter()
            .find(|s| s.component_slot == 0 && s.kind == StrokeKind::Zhe)
            .unwrap()
            .brush_size_px;
        assert!(
            trans_zhe_w > base_zhe_w,
            "transferred left radical Zhe should inherit heavier stroke weight cadence: base={base_zhe_w}, trans={trans_zhe_w}"
        );

        // 4) 几何拓扑门禁回归测试：「好」的右旁「子」绝不能劫持同笔顺签名的「妈」右旁「马」
        let hao = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "好".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();
        let fc_hao = FittedCharResult {
            expected_strokes: 0,
            ch: "好".into(),
            topology_source: "skeleton_prior".into(),
            crop_box: CharCropBox {
                x: 16,
                y: 16,
                w: 96,
                h: 96,
                col: 0,
                row: 0,
            },
            source_to_work: SourceToWorkAffine::default(),
            target_stats: InkImageStats {
                coverage_ratio: 0.22,
                mean_ink: 0.65,
                halo_to_core_ratio: 0.14,
                feibai_ratio: 0.02,
            },
            warm_start_metrics: FitLossMetrics {
                soft_iou: 0.80,
                ..Default::default()
            },
            post_material_metrics: FitLossMetrics {
                soft_iou: 0.82,
                ..Default::default()
            },
            final_metrics: FitLossMetrics {
                soft_iou: 0.88,
                ..Default::default()
            },
            iterations: 8,
            strokes: hao.strokes,
            target_work_ink: Vec::new(),
            warm_work_ink: Vec::new(),
            final_work_ink: Vec::new(),
        };
        let hao_rads = harvest_radical_prototypes(&[fc_hao]);
        let base_ma = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "妈".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();
        let trans_ma = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "妈".into(),
            script: "kaishu".into(),
            canvas_w: 128.0,
            canvas_h: 128.0,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(92.0),
            harvested_radicals: hao_rads,
            ..Default::default()
        })
        .characters
        .into_iter()
        .next()
        .unwrap();
        let mut right_max_delta = 0.0f32;
        for (a, b) in base_ma.strokes.iter().zip(trans_ma.strokes.iter()) {
            if a.component_slot == 1 {
                for (pa, pb) in a.points.iter().zip(b.points.iter()) {
                    let d = ((pa.x - pb.x).powi(2) + (pa.y - pb.y).powi(2)).sqrt();
                    right_max_delta = right_max_delta.max(d);
                }
            }
        }
        assert!(
            right_max_delta < 1.5,
            "right radical 马 in 妈 must not be hijacked by 子 from 好, right_max_delta={right_max_delta:.2}"
        );
    }

    #[test]
    fn stage4_blind_dna_inversion_recovers_shoujin_tilt_and_tall_aspect() {
        // 用瘦金体渲染两字「河林」为真迹图，不传 master_hint 盲反演，验证能自动反推出显著扛肩角与瘦长高宽比
        let cell = 96u32;
        let w = cell * 2;
        let h = cell;
        let mut world = InkPhysicsWorld::new(77, w, h);
        let mut atom_seq = 1u64;
        for (idx, ch) in ['河', '林'].iter().enumerate() {
            let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
                text: ch.to_string(),
                script: "kaishu".into(),
                master: Some("shoujin".into()),
                canvas_w: cell as f32,
                canvas_h: cell as f32,
                layout_mode: Some("single_char".into()),
                char_size_px: Some(cell as f32 * 0.78),
                ..Default::default()
            });
            let ox = idx as f32 * cell as f32;
            for st in &plan.characters[0].strokes {
                if st.points.len() < 2 {
                    continue;
                }
                let pts: Vec<StrokeSamplePoint> = st
                    .points
                    .iter()
                    .map(|p| StrokeSamplePoint {
                        x: ox + p.x,
                        y: p.y,
                        pressure: p.pressure.clamp(0.05, 1.0),
                        tilt_x: 0.0,
                        tilt_y: 0.0,
                        width: None,
                        width_left: None,
                        width_right: None,
                        nib_angle_deg: None,
                        dwell: 0.2,
                        time_ms: Some(p.time_ms),
                        dwell_ms: Some(p.dwell_ms),
                        z: None,
                        roll_deg: Some(p.roll_deg),
                        nib_ar: None,
                        tilt_angle_deg: None,
                    })
                    .collect();
                world.apply_stroke(&InkStrokeRequest {
                    layer_id: "truth",
                    atom_seq,
                    brush_name: "maobi-langhao",
                    size_px: st.brush_size_px.clamp(2.0, 40.0),
                    points: &pts,
                    use_reservoir: false,
                    fallback_tip_rgb: [14, 12, 10],
                    fallback_belly_rgb: [24, 22, 20],
                    fallback_tip_ink: 0.92,
                    fallback_belly_ink: 0.76,
                    fallback_water: 0.26,
                    paper_kind: XuanPaperKind::parse("xuan_raw"),
                    evolve_steps: 1,
                    entry_style: EntryStyle::parse(Some(&st.entry_style)),
                    exit_style: ExitStyle::parse(Some(&st.exit_style)),
                    edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
                    corner_style: CornerStyle::parse(Some(&st.corner_style)),
                    tip_side: TipSide::Auto,
                    dry_edge_crispness: 0.55,
                    ink_floor_luma: 0.06,
                    ..InkStrokeRequest::default()
                });
                atom_seq += 1;
            }
        }
        let base_rgba = vec![242u8; (w * h * 4) as usize];
        let mut rgba = base_rgba.clone();
        if let Some(layer) = world.layer("truth") {
            layer.composite_rect_over_base(
                PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: w as i32,
                    y1: h as i32,
                },
                w,
                h,
                &base_rgba,
                &mut rgba,
            );
        }

        let res = fit_calligraphy_plate(
            &rgba,
            w,
            h,
            "河林",
            &FitCalligraphyConfig {
                script: "kaishu".into(),
                master_hint: None,
                layout_mode: "horizontal_ltr".into(),
                script_variant: "auto".into(),
                work_size_px: 64,
                inner_passes: 1,
                seed: 77,
                enable_multires_pyramid: true,
            },
        );
        assert!(
            res.extracted_dna.stroke_metrics.heng_tilt_deg >= 6.5,
            "blind shoujin fit should recover steep heng_tilt_deg >= 6.5, got {:.2}",
            res.extracted_dna.stroke_metrics.heng_tilt_deg
        );
        assert!(
            res.extracted_dna.structure.aspect_ratio >= 1.05,
            "blind shoujin fit should recover tall aspect_ratio >= 1.05, got {:.2}",
            res.extracted_dna.structure.aspect_ratio
        );
        assert!(
            res.extracted_dna
                .style_brief
                .iter()
                .any(|s| s.contains("反演结字DNA") && s.contains("中宫") && s.contains("提按")),
            "style_brief should record full inverted geometric DNA summary"
        );
        assert!(
            res.fitted_material.tip_ink >= 0.72,
            "core-ink p90 estimation should keep thin dark shoujin tip_ink >= 0.72, got {:.3}",
            res.fitted_material.tip_ink
        );
        assert!(
            res.extracted_dna.brushwork.press_lift_amp > 0.0
                && res.extracted_dna.brushwork.press_lift_amp <= 1.2,
            "inverted press_lift_amp should be in valid range, got {:.2}",
            res.extracted_dna.brushwork.press_lift_amp
        );
    }

    #[test]
    fn merge_fit_plate_results_aggregates_dna_material_and_radicals() {
        assert!(merge_fit_plate_results(&[]).is_none());

        let mut p1 = FitPlateResult {
            text: "河林".into(),
            script: "kaishu".into(),
            work_size_px: 128,
            seal_pixels_removed: 0,
            paper_rgb: [242, 232, 210],
            is_rubbing_inverted: false,
            fitted_material: FittedMaterialParams::default(),
            extracted_material_rig: MaterialRig {
                brush_name: "maobi-langhao".into(),
                water_load: 0.28,
                tip_ink: 0.90,
                belly_ink: 0.72,
                paper_kind: "xuan_raw".into(),
                ink_glue: "pine_soot".into(),
            },
            extracted_dna: resolve_master_style_dna("kaishu", Some("shoujin")),
            mean_initial_loss: 0.35,
            mean_final_loss: 0.14,
            mean_final_iou: 0.85,
            mean_final_l1: 0.02,
            outer_evaluations: 20,
            total_inner_iterations: 1000,
            elapsed_ms: 400,
            fitted_nib_angle_deg: None,
            fitted_nib_ar: None,
            side_brush_ratio: 0.0,
            harvested_radicals: vec![HarvestedRadicalPrototype {
                source_char: '河',
                component_slot: 0,
                structure_kind: StructureKind::LeftRight,
                stroke_kinds: vec![StrokeKind::Dian, StrokeKind::Dian, StrokeKind::Ti],
                strokes_norm: vec![
                    vec![[0.2, 0.1], [0.5, 0.25]],
                    vec![[0.15, 0.4], [0.45, 0.52]],
                    vec![[0.2, 0.88], [0.6, 0.68]],
                ],
                entry_styles: vec!["lufeng".into(); 3],
                exit_styles: vec!["chuilu".into(); 3],
                mean_heng_tilt_deg: 12.0,
                stroke_width_ratios: vec![0.9, 1.0, 1.1],
                width_ratio: 1.0,
                aspect_ratio: 2.8,
                source_iou: 0.86,
            }],
            characters: Vec::new(),
        };
        p1.extracted_dna.stroke_metrics.heng_tilt_deg = 14.0;
        p1.extracted_dna.structure.aspect_ratio = 1.30;
        p1.extracted_dna.temperament.palace_tension = 0.20;
        p1.extracted_dna.temperament.axis_slant_deg = 4.0;
        p1.extracted_dna.brushwork.press_lift_amp = 0.70;
        p1.extracted_dna.brushwork.default_edge = "zhefeng".into();

        let mut p2 = p1.clone();
        p2.text = "明好".into();
        p2.mean_final_iou = 0.65;
        p2.extracted_material_rig.brush_name = "maobi-jianhao".into();
        p2.extracted_material_rig.water_load = 0.40;
        p2.extracted_material_rig.tip_ink = 0.80;
        p2.extracted_dna.stroke_metrics.heng_tilt_deg = 8.0;
        p2.extracted_dna.structure.aspect_ratio = 1.10;
        p2.extracted_dna.temperament.palace_tension = -0.10;
        p2.extracted_dna.temperament.axis_slant_deg = 1.0;
        p2.extracted_dna.brushwork.press_lift_amp = 0.50;
        p2.extracted_dna.brushwork.default_edge = "zhongfeng".into();
        p2.harvested_radicals = vec![HarvestedRadicalPrototype {
            source_char: '林',
            component_slot: 0,
            structure_kind: StructureKind::LeftRight,
            stroke_kinds: vec![
                StrokeKind::Heng,
                StrokeKind::Shu,
                StrokeKind::Pie,
                StrokeKind::Dian,
            ],
            strokes_norm: vec![
                vec![[0.1, 0.3], [0.9, 0.22]],
                vec![[0.5, 0.05], [0.5, 0.95]],
                vec![[0.5, 0.3], [0.1, 0.78]],
                vec![[0.5, 0.38], [0.85, 0.58]],
            ],
            entry_styles: vec!["lufeng".into(); 4],
            exit_styles: vec!["chuilu".into(); 4],
            mean_heng_tilt_deg: 15.0,
            stroke_width_ratios: vec![0.9, 1.1, 1.0, 0.8],
            width_ratio: 1.0,
            aspect_ratio: 2.5,
            source_iou: 0.82,
        }];

        let merged = merge_fit_plate_results(&[&p1, &p2]).expect("merged profile");
        assert_eq!(merged.plate_count, 2);
        assert_eq!(
            merged.material_rig.brush_name, "maobi-langhao",
            "higher-IoU plate should win weighted brush vote"
        );
        assert_eq!(
            merged.dna.brushwork.default_edge, "zhefeng",
            "higher-IoU plate should win weighted edge vote"
        );
        assert!(
            merged.dna.stroke_metrics.heng_tilt_deg > 11.0
                && merged.dna.stroke_metrics.heng_tilt_deg < 12.0,
            "weighted heng_tilt_deg should lean toward higher-IoU plate, got {:.2}",
            merged.dna.stroke_metrics.heng_tilt_deg
        );
        assert!(
            merged.dna.temperament.palace_tension > 0.05
                && merged.dna.temperament.palace_tension < 0.10,
            "weighted palace_tension should be ~0.07, got {:.3}",
            merged.dna.temperament.palace_tension
        );
        assert_eq!(
            merged.harvested_radicals.len(),
            2,
            "distinct radicals from both plates should be merged"
        );
    }

    #[test]
    fn mogu_v22_bidirectional_width_and_formal_heng_tilt_harmonization_work() {
        let mk_pt = |x: f32, y: f32, wl: f32, wr: f32| PlannedStrokePoint {
            x,
            y,
            z: 0.3,
            pressure: 0.72,
            tilt_x: 0.0,
            tilt_y: 0.0,
            roll_deg: 0.0,
            speed_px_s: 200.0,
            dwell_ms: 8.0,
            time_ms: 10.0,
            width_scale: Some(1.0),
            width_left: Some(wl),
            width_right: Some(wr),
            nib_angle_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        };
        let mk_st = |kind: StrokeKind, pts: Vec<PlannedStrokePoint>, bs: f32| PlannedStroke {
            stroke_index: 0,
            kind,
            is_primary: false,
            component_slot: 255,
            entry_style: "cangfeng".into(),
            exit_style: "huifeng".into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "round".into(),
            brush_size_px: bs,
            qiansi_from_prev: false,
            duration_ms: 100.0,
            recommended_pressure_curve: "test".into(),
            recommended_speed_curve: "test".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Airborne,
            key_actions: Vec::new(),
        };

        // 1) Bidirectional width harmony: 1 thick outlier (24px vs 10px med) + 1 thin outlier (3px vs 10px med)
        let mut ws = vec![
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(10.0, 20.0, 5.0, 5.0), mk_pt(90.0, 16.0, 5.0, 5.0)],
                10.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(10.0, 50.0, 5.0, 5.0), mk_pt(90.0, 46.0, 5.0, 5.0)],
                10.0,
            ),
            mk_st(
                StrokeKind::Shu,
                vec![mk_pt(50.0, 10.0, 12.0, 12.0), mk_pt(50.0, 90.0, 12.0, 12.0)],
                24.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(10.0, 80.0, 1.5, 1.5), mk_pt(90.0, 76.0, 1.5, 1.5)],
                3.0,
            ),
        ];
        harmonize_intra_char_widths(&mut ws);
        let w_thick = ws[2].points[0].width_left.unwrap() + ws[2].points[0].width_right.unwrap();
        let w_thin = ws[3].points[0].width_left.unwrap() + ws[3].points[0].width_right.unwrap();
        assert!(
            w_thick < 16.0,
            "thick outlier should converge <= 1.52x med, got {w_thick}"
        );
        assert!(
            w_thin > 3.5,
            "thin non-dot outlier should lift toward 0.58x med, got {w_thin}"
        );

        // 2) Formal kaishu multi-heng tilt harmonization pulls a -18 deg outlier toward median (~3 deg)
        let mut hs = vec![
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(20.0, 22.0, 4.0, 4.0), mk_pt(100.0, 18.0, 4.0, 4.0)],
                8.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(20.0, 52.0, 4.0, 4.0), mk_pt(100.0, 48.0, 4.0, 4.0)],
                8.0,
            ),
            mk_st(
                StrokeKind::Heng,
                vec![mk_pt(20.0, 75.0, 4.0, 4.0), mk_pt(100.0, 101.0, 4.0, 4.0)],
                8.0,
            ),
        ];
        let mut hs_xingshu = hs.clone();
        harmonize_intra_char_heng_tilts(&mut hs, "kaishu");
        harmonize_intra_char_heng_tilts(&mut hs_xingshu, "xingshu");
        let dy_kaishu = (hs[2].points[1].y - hs[2].points[0].y).abs();
        let dy_xingshu = (hs_xingshu[2].points[1].y - hs_xingshu[2].points[0].y).abs();
        assert!(
            dy_kaishu < 12.0,
            "kaishu outlier heng should align closer to median, dy={dy_kaishu}"
        );
        assert!(
            (dy_xingshu - 26.0).abs() < 0.01,
            "xingshu heng should remain untouched, dy={dy_xingshu}"
        );
    }

    #[test]
    fn golden_multihypothesis_h1_h2_h3_topology_selection() {
        let ws = 64usize;
        // 构造干净的十字墨迹 + 额外一条偏离先验的残差短横，验证 H1/H2/H3 联合选择器候选数 <= 12 且确定性一致
        let mut target_ink = vec![0.0f32; ws * ws];
        for y in 16..48 {
            for x in 29..35 {
                target_ink[y * ws + x] = 0.90;
            }
        }
        for y in 29..35 {
            for x in 14..50 {
                target_ink[y * ws + x] = 0.90;
            }
        }
        // 额外右下残差短笔（检验 H3 混合残差补全能力）
        for y in 44..49 {
            for x in 42..54 {
                target_ink[y * ws + x] = 0.88;
            }
        }
        let field = TargetField::new(&target_ink, ws);
        let stats = compute_ink_image_stats(&target_ink, ws);
        let mut s0 = mk_stroke(vec![mk_pt(15.0, 32.0, 0.7), mk_pt(49.0, 32.0, 0.7)]);
        s0.stroke_index = 0;
        s0.kind = StrokeKind::Heng;
        s0.brush_size_px = 5.5;
        let mut s1 = mk_stroke(vec![mk_pt(32.0, 17.0, 0.7), mk_pt(32.0, 47.0, 0.7)]);
        s1.stroke_index = 1;
        s1.kind = StrokeKind::Shu;
        s1.brush_size_px = 5.5;
        let prior = vec![s0, s1];

        let sel1 = select_best_topology_hypothesis(
            &prior,
            &prior,
            &target_ink,
            &field,
            stats,
            ws,
            "xingshu",
        );
        let sel2 = select_best_topology_hypothesis(
            &prior,
            &prior,
            &target_ink,
            &field,
            stats,
            ws,
            "xingshu",
        );
        assert!(
            sel1.candidate_count >= 2 && sel1.candidate_count <= 12,
            "H1/H2/H3 candidate_count must be in 2..=12, got {}",
            sel1.candidate_count
        );
        assert_eq!(sel1.winning_hypothesis, sel2.winning_hypothesis);
        assert_eq!(sel1.strokes.len(), sel2.strokes.len());
        assert!(
            sel1.winning_score.is_finite() && !sel1.strokes.is_empty(),
            "winning topology must have finite score and non-empty strokes"
        );
        assert!(
            matches!(
                sel1.topology_source.as_str(),
                "skeleton_prior" | "ink_medial_axis" | "hybrid_prior_medial"
            ),
            "unexpected topology_source: {}",
            sel1.topology_source
        );
    }

    #[test]
    fn golden_multires_pyramid_128_to_256_accuracy_and_dimensions() {
        let w = 256u32;
        let h = 256u32;
        let base_rgba = vec![242u8; (w * h * 4) as usize];
        let mut rgba = base_rgba.clone();
        let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: "十".into(),
            script: "kaishu".into(),
            canvas_w: w as f32,
            canvas_h: h as f32,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(180.0),
            seed: 42,
            ..PlanCalligraphyStrokesRequest::default()
        });
        let mut world = InkPhysicsWorld::new(42, w, h);
        for (atom_seq, st) in plan.characters[0].strokes.iter().enumerate() {
            let pts: Vec<StrokeSamplePoint> = st
                .points
                .iter()
                .map(|p| StrokeSamplePoint {
                    x: p.x,
                    y: p.y,
                    pressure: p.pressure.clamp(0.05, 1.0),
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    width: None,
                    width_left: None,
                    width_right: None,
                    nib_angle_deg: None,
                    dwell: 0.2,
                    time_ms: Some(p.time_ms),
                    dwell_ms: Some(p.dwell_ms),
                    z: None,
                    roll_deg: Some(p.roll_deg),
                    nib_ar: None,
                    tilt_angle_deg: None,
                })
                .collect();
            world.apply_stroke(&InkStrokeRequest {
                layer_id: "truth",
                atom_seq: atom_seq as u64 + 1,
                brush_name: "maobi-jianhao",
                size_px: st.brush_size_px.clamp(2.0, 40.0),
                points: &pts,
                use_reservoir: false,
                fallback_tip_rgb: [14, 12, 10],
                fallback_belly_rgb: [24, 22, 20],
                fallback_tip_ink: 0.92,
                fallback_belly_ink: 0.76,
                fallback_water: 0.35,
                paper_kind: XuanPaperKind::parse("xuan_raw"),
                evolve_steps: 1,
                entry_style: EntryStyle::parse(Some(&st.entry_style)),
                exit_style: ExitStyle::parse(Some(&st.exit_style)),
                edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
                corner_style: CornerStyle::parse(Some(&st.corner_style)),
                tip_side: TipSide::Auto,
                dry_edge_crispness: 0.45,
                ink_floor_luma: 0.06,
                ..InkStrokeRequest::default()
            });
        }
        if let Some(layer) = world.layer("truth") {
            layer.composite_rect_over_base(
                PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: w as i32,
                    y1: h as i32,
                },
                w,
                h,
                &base_rgba,
                &mut rgba,
            );
        }

        let cfg = FitCalligraphyConfig {
            script: "kaishu".into(),
            master_hint: None,
            layout_mode: "single_char".into(),
            script_variant: "auto".into(),
            work_size_px: 256,
            inner_passes: 2,
            seed: 42,
            enable_multires_pyramid: true,
        };
        let res = fit_calligraphy_plate(&rgba, w, h, "十", &cfg);
        assert_eq!(res.work_size_px, 256);
        assert_eq!(res.characters.len(), 1);
        let fc = &res.characters[0];
        assert_eq!(fc.target_work_ink.len(), 256 * 256);
        assert_eq!(fc.final_work_ink.len(), 256 * 256);
        assert!(
            fc.final_metrics.soft_iou >= 0.55,
            "128->256 pyramid should maintain high soft_iou >= 0.55, got {:.3}",
            fc.final_metrics.soft_iou
        );
        assert!(
            fc.final_metrics.total_loss <= fc.post_material_metrics.total_loss + 1e-4,
            "high-res ROI refinement must never regress vs upsampled baseline ({:.4} vs {:.4})",
            fc.final_metrics.total_loss,
            fc.post_material_metrics.total_loss
        );
    }

    #[test]
    fn golden_fused_metrics_and_chamfer_dt_exact_equivalence() {
        use crate::callig_fit_ir::{
            chamfer_distance_to_set, compute_coarse_l1, compute_extended_metrics_with_cache,
            compute_halo_and_feibai_ratios, TargetFieldCache,
        };
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        let mut pred = vec![0.0f32; ws * ws];
        for y in 12..52 {
            for x in 20..44 {
                target[y * ws + x] = if (24..40).contains(&x) { 0.85 } else { 0.25 };
            }
        }
        for y in 14..50 {
            for x in 22..45 {
                pred[y * ws + x] = if (25..41).contains(&x) { 0.80 } else { 0.22 };
            }
        }
        let cache = TargetFieldCache::build(&target, ws);
        let mut s0 = mk_stroke(vec![mk_pt(32.0, 14.0, 0.8), mk_pt(32.0, 50.0, 0.8)]);
        s0.kind = StrokeKind::Shu;
        s0.brush_size_px = 8.0;
        let strokes = vec![s0];
        let (qm, _hotspots, _se) = compute_extended_metrics_with_cache(
            &target,
            &pred,
            &strokes,
            &cache,
            1000.0 / ws as f32,
        );

        let ref_coarse = compute_coarse_l1(&target, &pred, ws);
        let (ref_halo, ref_feibai) = compute_halo_and_feibai_ratios(&pred, ws);
        assert!(
            (qm.l1_coarse - ref_coarse).abs() < 1e-5,
            "fused l1_coarse {} != ref {}",
            qm.l1_coarse,
            ref_coarse
        );
        assert!(
            (qm.halo_diff - (cache.halo_ratio - ref_halo).abs()).abs() < 1e-5,
            "fused halo_diff mismatch"
        );
        assert!(
            (qm.feibai_diff - (cache.feibai_ratio - ref_feibai).abs()).abs() < 1e-5,
            "fused feibai_diff mismatch"
        );

        let mut bin = vec![0u8; 32 * 32];
        bin[16 * 32 + 16] = 1;
        let dt = chamfer_distance_to_set(&bin, 32);
        assert_eq!(dt[16 * 32 + 16], 0.0);
        assert!((dt[16 * 32 + 20] - 4.0).abs() < 1e-5);
        assert!((dt[20 * 32 + 20] - 4.0 * core::f32::consts::SQRT_2).abs() < 1e-4);
    }

    #[test]
    fn regression_abbreviated_xingshu_prefers_fluid_medial_topology() {
        let ws = 64usize;
        // 模拟齐白石高度省笔/绞转的连笔墨团（单一紧凑连写曲线），而标准先验有 6 条分散直笔
        let mut target_ink = vec![0.0f32; ws * ws];
        for i in 0..80 {
            let t = i as f32 / 79.0;
            let x = 22.0 + 20.0 * (t * core::f32::consts::PI * 2.0).sin() * 0.7;
            let y = 14.0 + 36.0 * t;
            for dy in -3isize..=3 {
                for dx in -3isize..=3 {
                    if dx * dx + dy * dy <= 10 {
                        let px = (x.round() as isize + dx).clamp(0, ws as isize - 1) as usize;
                        let py = (y.round() as isize + dy).clamp(0, ws as isize - 1) as usize;
                        target_ink[py * ws + px] = 0.88;
                    }
                }
            }
        }
        let field = TargetField::new(&target_ink, ws);
        let stats = compute_ink_image_stats(&target_ink, ws);
        // 6 条偏离实际连笔墨团的标准字库先验
        let prior = vec![
            mk_stroke(vec![mk_pt(8.0, 10.0, 0.7), mk_pt(56.0, 10.0, 0.7)]),
            mk_stroke(vec![mk_pt(10.0, 10.0, 0.7), mk_pt(10.0, 54.0, 0.7)]),
            mk_stroke(vec![mk_pt(54.0, 10.0, 0.7), mk_pt(54.0, 54.0, 0.7)]),
            mk_stroke(vec![mk_pt(12.0, 28.0, 0.7), mk_pt(52.0, 28.0, 0.7)]),
            mk_stroke(vec![mk_pt(12.0, 44.0, 0.7), mk_pt(52.0, 44.0, 0.7)]),
            mk_stroke(vec![mk_pt(10.0, 54.0, 0.7), mk_pt(54.0, 54.0, 0.7)]),
        ];
        let sel = select_best_topology_hypothesis(
            &prior,
            &prior,
            &target_ink,
            &field,
            stats,
            ws,
            "xingshu",
        );
        assert_eq!(
            sel.topology_source, "ink_medial_axis",
            "abbreviated coiled xingshu should choose ink_medial_axis instead of rigid template, got {} ({})",
            sel.topology_source, sel.winning_hypothesis
        );
    }

    #[test]
    fn regression_tight_tall_crop_preserves_strokes_and_width_calibration() {
        // 模拟紧框瘦高字（w=60, h=140），顶底笔画紧贴裁切框 y=0..4 和 y=135..139
        let pw = 60u32;
        let ph = 140u32;
        let mut ink_map = vec![0.0f32; (pw * ph) as usize];
        // 顶部短横（紧贴 y=0..4）
        for y in 0..5 {
            for x in 18..42 {
                ink_map[(y * pw + x) as usize] = 0.90;
            }
        }
        // 中竖（宽 10px）
        for y in 20..120 {
            for x in 25..35 {
                ink_map[(y * pw + x) as usize] = 0.92;
            }
        }
        // 底部短横（紧贴 y=135..139）
        for y in 135..140 {
            for x in 16..44 {
                ink_map[(y * pw + x) as usize] = 0.90;
            }
        }
        let plate = PreprocessedPlate {
            width: pw,
            height: ph,
            paper_rgb: [242, 236, 224],
            is_rubbing_inverted: false,
            ink_map,
            clean_rgba: vec![244u8; (pw * ph * 4) as usize],
            seal_pixels_removed: 0,
        };
        let crop = CharCropBox {
            x: 0,
            y: 0,
            w: pw,
            h: ph,
            col: 0,
            row: 0,
        };
        let ws = 256u32;
        let (work_ink, _rgba, affine) = crop_and_resample_ink_aspect_preserving(&plate, crop, ws);
        // 验证 8% 安全留白有效，顶底笔画未被 denoise_char_ink 误删
        assert!(
            affine.pad_y >= 18.0,
            "tight crop must have >= 8% vertical safety pad, got {}",
            affine.pad_y
        );
        let top_y = (affine.pad_y + 2.0 * affine.scale).round() as usize;
        let bot_y = (affine.pad_y + 137.0 * affine.scale).round() as usize;
        let mid_x = (ws / 2) as usize;
        assert!(
            work_ink[top_y * ws as usize + mid_x] > 0.5,
            "top stroke of tight tall crop must NOT be erased by border denoise"
        );
        assert!(
            work_ink[bot_y * ws as usize + mid_x] > 0.5,
            "bottom stroke of tight tall crop must NOT be erased by border denoise"
        );

        // 验证直接法线截宽校准：初始宽度故意偏细 50%，校准后应贴近真实宽度（10 * affine.scale）
        let expected_w = 10.0 * affine.scale;
        let mut s = mk_stroke(vec![
            mk_pt(mid_x as f32, affine.pad_y + 30.0 * affine.scale, 0.8),
            mk_pt(mid_x as f32, affine.pad_y + 70.0 * affine.scale, 0.8),
            mk_pt(mid_x as f32, affine.pad_y + 110.0 * affine.scale, 0.8),
        ]);
        s.brush_size_px = expected_w * 0.45;
        let mut strokes = vec![s];
        calibrate_stroke_normal_widths(&mut strokes, &work_ink, ws as usize);
        let mid_pt = &strokes[0].points[1];
        let cal_w = mid_pt.width_left.unwrap_or(0.0) + mid_pt.width_right.unwrap_or(0.0);
        let rel_err = (cal_w - expected_w).abs() / expected_w;
        assert!(
            rel_err < 0.22,
            "normal width calibration should converge within 22% rel_err, got cal_w={:.2} vs expected={:.2} (err={:.2})",
            cal_w, expected_w, rel_err
        );
    }

    #[test]
    fn regression_vertical_column_cc_refinement_prevents_stroke_bleeding() {
        // 模拟竖列：上方扁字「三」（y=14..46，字内横间 4px）+ 紧邻下方高字「百」（y=54..158，字间白谷 8px）
        let w = 96u32;
        let h = 180u32;
        let mut ink_map = vec![0.0f32; (w * h) as usize];
        // 上字「三」的三横（底横在 y=38..46）
        for &(y0, y1, x0, x1) in &[(14, 21, 24, 72), (25, 32, 28, 68), (38, 46, 18, 78)] {
            for y in y0..y1 {
                for x in x0..x1 {
                    ink_map[(y * w + x) as usize] = 0.88;
                }
            }
        }
        // 下字「百」（起笔横在 y=54..62，字内间隙 4px，主体方框在 y=66..158）
        for y in 54..62 {
            for x in 18..78 {
                ink_map[(y * w + x) as usize] = 0.88;
            }
        }
        for y in 66..158 {
            for x in 24..34 {
                ink_map[(y * w + x) as usize] = 0.88;
            }
            for x in 62..72 {
                ink_map[(y * w + x) as usize] = 0.88;
            }
        }
        for y in 148..158 {
            for x in 24..72 {
                ink_map[(y * w + x) as usize] = 0.88;
            }
        }
        let plate = PreprocessedPlate {
            width: w,
            height: h,
            paper_rgb: [242, 236, 224],
            is_rubbing_inverted: false,
            ink_map,
            clean_rgba: vec![244u8; (w * h * 4) as usize],
            seal_pixels_removed: 0,
        };
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 2);
        assert_eq!(boxes.len(), 2);
        // 第 0 字（三）必须完整包住底横 (y<=46) 且不得串入第 1 字起笔 (y>=54)
        let b0_bottom = boxes[0].y + boxes[0].h;
        let b1_top = boxes[1].y;
        assert!(
            (46..=54).contains(&b0_bottom),
            "top char bottom {} should keep 三's bottom heng without bleeding into 百 (y>=54)",
            b0_bottom
        );
        assert!(
            (46..=54).contains(&b1_top),
            "bottom char top {} should keep 百's top stroke without bleeding into 三 (y<=46)",
            b1_top
        );
    }

    #[test]
    fn regression_ir_exports_per_stroke_opacity_water_dry_brush() {
        use crate::callig_fit_ir::{
            export_glyph_ir_and_residual, replay_glyph_ir, IrExportMeta, MaterialIr,
        };
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        // 笔画 0：浓焦干笔（y=18..24，核心 0.92，无外缘水晕）
        for y in 18..24 {
            for x in 12..52 {
                target[y * ws + x] = 0.92;
            }
        }
        // 笔画 1：淡墨湿晕笔（y=42..46 核心 0.36，外缘 3px 淡晕 0.18）
        for y in 39..50 {
            for x in 12..52 {
                target[y * ws + x] = if (42..46).contains(&y) { 0.36 } else { 0.18 };
            }
        }
        let mut s0 = mk_stroke(vec![mk_pt(14.0, 21.0, 0.8), mk_pt(50.0, 21.0, 0.8)]);
        s0.stroke_index = 0;
        s0.brush_size_px = 6.0;
        let mut s1 = mk_stroke(vec![mk_pt(14.0, 44.0, 0.8), mk_pt(50.0, 44.0, 0.8)]);
        s1.stroke_index = 1;
        s1.brush_size_px = 4.0;

        let fc = FittedCharResult {
            expected_strokes: 0,
            ch: "二".into(),
            topology_source: "skeleton_prior".into(),
            crop_box: CharCropBox {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
                col: 0,
                row: 0,
            },
            source_to_work: SourceToWorkAffine::from_crop(
                CharCropBox {
                    x: 0,
                    y: 0,
                    w: 64,
                    h: 64,
                    col: 0,
                    row: 0,
                },
                64,
            ),
            target_stats: compute_ink_image_stats(&target, ws),
            warm_start_metrics: FitLossMetrics::default(),
            post_material_metrics: FitLossMetrics::default(),
            final_metrics: FitLossMetrics::default(),
            iterations: 1,
            strokes: vec![s0, s1],
            target_work_ink: target.clone(),
            warm_work_ink: target.clone(),
            final_work_ink: target,
        };
        let mat_ir = MaterialIr {
            fitted_material: FittedMaterialParams::default(),
            fitted_nib_angle_deg: None,
            fitted_nib_ar: None,
            side_brush_ratio: 0.0,
            confidence: 0.9,
            carrier_obs: None,
            bristle_physics: None,
        };
        let meta = IrExportMeta::default();
        let (glyph_ir, _) = export_glyph_ir_and_residual(&fc, 0, "xingshu", 64, &mat_ir, &meta);
        assert_eq!(glyph_ir.strokes.len(), 2);
        let st0 = &glyph_ir.strokes[0];
        let st1 = &glyph_ir.strokes[1];
        assert!(
            st0.opacity > st1.opacity + 0.30,
            "dark stroke opacity ({:.3}) should clearly exceed faint stroke opacity ({:.3})",
            st0.opacity,
            st1.opacity
        );
        assert!(
            st1.water > st0.water + 0.15,
            "wet halo stroke water ({:.3}) should clearly exceed crisp dry stroke water ({:.3})",
            st1.water,
            st0.water
        );
        let replayed = replay_glyph_ir(&glyph_ir, &mat_ir, 64).expect("replay should succeed");
        assert_eq!(replayed.len(), 64 * 64 * 4);
    }

    #[test]
    fn regression_dense_counter_char_no_width_bloat_or_counter_clog() {
        // 构造带清晰内部田字白格的密字「畫」样本，确认不会因行书省笔误判或法线测宽失控导致单笔膨胀糊死白孔
        let ws = 128usize;
        let mut target = vec![0.0f32; ws * ws];
        // 外框与田字内部格线（线宽 6px，内部留出 4 个清晰白格）
        let mut draw_rect = |x0: usize, y0: usize, x1: usize, y1: usize| {
            for y in y0..y1.min(ws) {
                for x in x0..x1.min(ws) {
                    target[y * ws + x] = 0.92;
                }
            }
        };
        draw_rect(22, 16, 106, 23); // 顶横
        draw_rect(22, 102, 106, 110); // 底横
        draw_rect(26, 36, 102, 42); // 田顶
        draw_rect(26, 60, 102, 66); // 田横
        draw_rect(26, 84, 102, 90); // 田底
        draw_rect(26, 36, 33, 90); // 田左
        draw_rect(61, 16, 68, 90); // 中竖
        draw_rect(95, 36, 102, 90); // 田右

        let (cmask, holes) = compute_internal_white_counter_mask(&target, ws);
        assert!(
            holes >= 4,
            "expected >= 4 internal white counters, got {holes}"
        );

        // 把目标图打包成白底黑字 RGBA 送入 fit_calligraphy_plate
        let mut rgba = vec![245u8; ws * ws * 4];
        for i in 0..(ws * ws) {
            let v = ((1.0 - target[i]) * 245.0).clamp(10.0, 245.0) as u8;
            rgba[i * 4] = v;
            rgba[i * 4 + 1] = v;
            rgba[i * 4 + 2] = v;
            rgba[i * 4 + 3] = 255;
        }
        let cfg = FitCalligraphyConfig {
            script: "xingshu".into(),
            layout_mode: "single_char".into(),
            work_size_px: 128,
            seed: 42,
            ..Default::default()
        };
        let res = fit_calligraphy_plate(&rgba, ws as u32, ws as u32, "畫", &cfg);
        assert_eq!(res.characters.len(), 1);
        let fc = &res.characters[0];
        let max_bs = fc
            .strokes
            .iter()
            .map(|s| s.brush_size_px)
            .fold(0.0f32, f32::max);
        let mass_r = compute_ink_mass_ratio(&fc.final_work_ink, &fc.target_work_ink);
        let clog = compute_counter_clog_ratio(&fc.final_work_ink, &cmask);
        assert!(
            max_bs <= 24.0,
            "single stroke brush_size_px bloated to {max_bs:.1} (should stay <= 24px on 128 grid)"
        );
        assert!(
            (0.75..=1.22).contains(&mass_r),
            "ink_mass_ratio {mass_r:.3} drifted outside [0.75, 1.22]"
        );
        assert!(
            clog < 0.45,
            "internal white counters clogged too heavily: clog={clog:.3}"
        );
    }

    #[test]
    fn regression_vertical_dp_filters_diagonal_whisker_and_prevents_double_merge() {
        // 构造 100×520 竖列：5 个正常汉字块 + 第 3 与第 4 字之间一条斜穿画面的细虾须干扰线
        let w = 100usize;
        let h = 520usize;
        let mut ink = vec![0.0f32; w * h];
        let char_ys = [
            (20usize, 82usize),
            (105, 168),
            (190, 252),
            (315, 378),
            (402, 466),
        ];
        for &(y0, y1) in &char_ys {
            // 每个字画两横两竖组成正常笔宽（8px）方框
            for y in y0..(y0 + 9) {
                for x in 22..78 {
                    ink[y * w + x] = 0.90;
                }
            }
            for y in (y1 - 9)..y1 {
                for x in 22..78 {
                    ink[y * w + x] = 0.90;
                }
            }
            for y in y0..y1 {
                for x in 24..32 {
                    ink[y * w + x] = 0.90;
                }
                for x in 68..76 {
                    ink[y * w + x] = 0.90;
                }
            }
        }
        // 在 y=266..304 之间画一条 2px 细斜虾须线（穿过左边界到右半区）
        for t in 0..38 {
            let y = 266 + t;
            let x = 2 + (t * 2).min(w - 4);
            ink[y * w + x] = 0.65;
            ink[y * w + (x + 1).min(w - 1)] = 0.65;
        }
        let plate = PreprocessedPlate {
            width: w as u32,
            height: h as u32,
            ink_map: ink,
            clean_rgba: vec![245u8; w * h * 4],
            paper_rgb: [245, 242, 234],
            is_rubbing_inverted: false,
            seal_pixels_removed: 0,
        };
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 5);
        assert_eq!(boxes.len(), 5, "expected 5 segmented chars");
        // 每个切出框的中心 y 应准确落入对应真实汉字范围，既未把虾须占格，也未把任意两字合并
        for (i, (b, &(y0, y1))) in boxes.iter().zip(char_ys.iter()).enumerate() {
            let cy = b.y as usize + b.h as usize / 2;
            assert!(
                cy + 12 >= y0 && cy <= y1 + 12,
                "char {i} center y={cy} missed expected [{y0}, {y1}] (box={b:?})"
            );
            assert!(
                (b.h as usize) < 115,
                "char {i} box height {} looks double-merged (box={b:?})",
                b.h
            );
        }
    }

    #[test]
    fn regression_pyramid_256_does_not_double_apply_size_scale() {
        // 构造简单「十」字在 work_size=256 下触发金字塔 refine_hi，验证不会二次叠加 size_scale 导致墨量暴涨
        let s = 128usize;
        let mut rgba = vec![245u8; s * s * 4];
        for y in 18..110 {
            for x in 59..69 {
                let o = (y * s + x) * 4;
                rgba[o] = 20;
                rgba[o + 1] = 20;
                rgba[o + 2] = 20;
            }
        }
        for y in 58..68 {
            for x in 20..108 {
                let o = (y * s + x) * 4;
                rgba[o] = 20;
                rgba[o + 1] = 20;
                rgba[o + 2] = 20;
            }
        }
        let cfg = FitCalligraphyConfig {
            script: "kaishu".into(),
            layout_mode: "single_char".into(),
            work_size_px: 256,
            seed: 7,
            ..Default::default()
        };
        let res = fit_calligraphy_plate(&rgba, s as u32, s as u32, "十", &cfg);
        assert_eq!(res.characters.len(), 1);
        let fc = &res.characters[0];
        let mass_r = compute_ink_mass_ratio(&fc.final_work_ink, &fc.target_work_ink);
        assert!(
            (0.78..=1.22).contains(&mass_r),
            "256px pyramid ink_mass_ratio={mass_r:.3} (double size_scale regression)"
        );
        assert!(
            fc.final_metrics.soft_iou >= 0.72,
            "256px pyramid soft_iou too low: {:.3}",
            fc.final_metrics.soft_iou
        );
    }

    #[test]
    fn internal_white_ratio_distinguishes_hollow_counter_from_solid_blob() {
        let ws = 64usize;
        let mut hollow = vec![0.0f32; ws * ws];
        for y in 12..52 {
            for x in 12..52 {
                let on_border = !(18..46).contains(&x) || !(18..46).contains(&y);
                if on_border {
                    hollow[y * ws + x] = 0.9;
                }
            }
        }
        let r_hollow = compute_internal_white_ratio(&hollow, ws);
        assert!(
            r_hollow > 0.35 && r_hollow < 0.70,
            "expected hollow square internal_white_ratio in (0.35, 0.70), got {r_hollow:.3}"
        );

        let mut solid = vec![0.0f32; ws * ws];
        for y in 12..52 {
            for x in 12..52 {
                solid[y * ws + x] = 0.9;
            }
        }
        let r_solid = compute_internal_white_ratio(&solid, ws);
        assert!(
            r_solid < 1e-4,
            "expected solid blob internal_white_ratio == 0.0, got {r_solid:.3}"
        );

        // Calligraphic brush joins often leave a 1px corner hairline gap in a closed
        // counter (e.g. 田/國). Morphological closing should seal that 1px gap so
        // internal_white_ratio still detects the open interior counter.
        let mut hairline = hollow.clone();
        for x in 12..18 {
            hairline[17 * ws + x] = 0.0;
        }
        let r_hairline = compute_internal_white_ratio(&hairline, ws);
        assert!(
            r_hairline > 0.25 && r_hairline < 0.70,
            "expected 1px hairline-gap square internal_white_ratio in (0.25, 0.70), got {r_hairline:.3}"
        );

        // At 256px work-size, the same ~1.5% em corner gap is 4px wide and must still be sealed.
        let ws256 = 256usize;
        let mut h256 = vec![0.0f32; ws256 * ws256];
        for y in 48..208 {
            for x in 48..208 {
                if !(72..184).contains(&x) || !(72..184).contains(&y) {
                    h256[y * ws256 + x] = 0.9;
                }
            }
        }
        for y in 68..72 {
            for x in 48..72 {
                h256[y * ws256 + x] = 0.0;
            }
        }
        let r_h256 = compute_internal_white_ratio(&h256, ws256);
        assert!(
            r_h256 > 0.25 && r_h256 < 0.70,
            "expected 256px 4px-gap square internal_white_ratio in (0.25, 0.70), got {r_h256:.3}"
        );
    }

    #[test]
    fn systematic_width_bias_correction_trims_bloated_stroke() {
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        for y in 28..36 {
            for x in 10..54 {
                target[y * ws + x] = 0.92;
            }
        }
        let stats = compute_ink_image_stats(&target, ws);
        let pts: Vec<PlannedStrokePoint> = (0..12)
            .map(|i| {
                let t = i as f32 / 11.0;
                let mut pt = mk_pt(12.0 + 40.0 * t, 31.5, t * 120.0);
                pt.pressure = 0.9;
                pt.width_left = Some(6.0);
                pt.width_right = Some(6.0);
                pt
            })
            .collect();
        let mut st = mk_stroke(pts);
        st.brush_size_px = 12.0;
        let mut strokes = vec![st];
        let unit_mat = FittedMaterialParams {
            size_scale: 1.0,
            ..FittedMaterialParams::default()
        };
        let mut ink = render_strokes_to_ink_map(&strokes, &unit_mat, ws as u32, 11);
        let mut metrics = evaluate_fit_loss(&ink, &target, stats, ws, 0.0);
        let (werr_before, bias_before) = estimate_width_bias(&strokes, &target, ws);
        assert!(
            bias_before > 1.25 && werr_before > 0.25,
            "precondition failed: bias={bias_before:.3}, werr={werr_before:.3}"
        );

        correct_systematic_width_bias(
            &mut strokes,
            &mut ink,
            &mut metrics,
            &target,
            stats,
            &unit_mat,
            ws as u32,
            11,
        );
        let (werr_after, bias_after) = estimate_width_bias(&strokes, &target, ws);
        assert!(
            werr_after + 0.05 < werr_before,
            "width_rel_err should drop significantly: before={werr_before:.3}, after={werr_after:.3}, bias_after={bias_after:.3}"
        );
    }

    #[test]
    fn systematic_width_bias_correction_trims_only_bloated_stroke_without_iou_regression() {
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        // Stroke 0 (top): 6px thick bar (y in 14..20), fitted bloated to 12px
        for y in 14..20 {
            for x in 10..54 {
                target[y * ws + x] = 0.92;
            }
        }
        // Stroke 1 (bottom): 6px thick bar (y in 42..48), already accurate at 6px
        for y in 42..48 {
            for x in 10..54 {
                target[y * ws + x] = 0.92;
            }
        }
        let stats = compute_ink_image_stats(&target, ws);
        let mk_bar = |y_mid: f32, half_w: f32| -> PlannedStroke {
            let pts: Vec<PlannedStrokePoint> = (0..12)
                .map(|i| {
                    let t = i as f32 / 11.0;
                    let mut pt = mk_pt(12.0 + 40.0 * t, y_mid, t * 120.0);
                    pt.pressure = 0.9;
                    pt.width_left = Some(half_w);
                    pt.width_right = Some(half_w);
                    pt
                })
                .collect();
            let mut st = mk_stroke(pts);
            st.brush_size_px = half_w * 2.0;
            st
        };
        let mut strokes = vec![mk_bar(16.5, 6.0), mk_bar(44.5, 3.0)];
        let unit_mat = FittedMaterialParams {
            size_scale: 1.0,
            ..FittedMaterialParams::default()
        };
        let mut ink = render_strokes_to_ink_map(&strokes, &unit_mat, ws as u32, 19);
        let mut metrics = evaluate_fit_loss(&ink, &target, stats, ws, 0.0);
        let iou_before = metrics.soft_iou;
        let (werr_before, _) = estimate_width_bias(&strokes, &target, ws);
        let exact_w_before = strokes[1].brush_size_px;

        correct_systematic_width_bias(
            &mut strokes,
            &mut ink,
            &mut metrics,
            &target,
            stats,
            &unit_mat,
            ws as u32,
            19,
        );
        let (werr_after, _) = estimate_width_bias(&strokes, &target, ws);
        assert!(
            werr_after + 0.05 < werr_before,
            "per-stroke width_rel_err should drop: before={werr_before:.3}, after={werr_after:.3}"
        );
        assert!(
            metrics.soft_iou + 0.005 >= iou_before,
            "soft_iou must not regress: before={iou_before:.3}, after={:.3}",
            metrics.soft_iou
        );
        assert!(
            (strokes[1].brush_size_px - exact_w_before).abs() < 1e-4,
            "accurate stroke must not be shrunk: before={exact_w_before}, after={}",
            strokes[1].brush_size_px
        );
        assert!(
            strokes[0].brush_size_px < 11.5,
            "bloated stroke should be trimmed: got {}",
            strokes[0].brush_size_px
        );
    }

    #[test]
    fn systematic_width_bias_correction_expands_thin_stroke() {
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        for y in 26..38 {
            for x in 10..54 {
                target[y * ws + x] = 0.92;
            }
        }
        let stats = compute_ink_image_stats(&target, ws);
        let pts: Vec<PlannedStrokePoint> = (0..12)
            .map(|i| {
                let t = i as f32 / 11.0;
                let mut pt = mk_pt(12.0 + 40.0 * t, 31.5, t * 120.0);
                pt.pressure = 0.9;
                pt.width_left = Some(2.0);
                pt.width_right = Some(2.0);
                pt
            })
            .collect();
        let mut st = mk_stroke(pts);
        st.brush_size_px = 4.0;
        let mut strokes = vec![st];
        let unit_mat = FittedMaterialParams {
            size_scale: 1.0,
            ..FittedMaterialParams::default()
        };
        let mut ink = render_strokes_to_ink_map(&strokes, &unit_mat, ws as u32, 23);
        let mut metrics = evaluate_fit_loss(&ink, &target, stats, ws, 0.0);
        let iou_before = metrics.soft_iou;
        let (werr_before, bias_before) = estimate_width_bias(&strokes, &target, ws);
        assert!(
            bias_before < 0.85 && werr_before > 0.20,
            "precondition failed: bias={bias_before:.3}, werr={werr_before:.3}"
        );
        let w_before = strokes[0].brush_size_px;
        correct_systematic_width_bias(
            &mut strokes,
            &mut ink,
            &mut metrics,
            &target,
            stats,
            &unit_mat,
            ws as u32,
            23,
        );
        let (werr_after, bias_after) = estimate_width_bias(&strokes, &target, ws);
        assert!(
            strokes[0].brush_size_px > w_before + 0.3,
            "thin stroke should be expanded: before={w_before:.2}, after={:.2}, bias_before={bias_before:.3}",
            strokes[0].brush_size_px
        );
        assert!(
            werr_after + 0.04 < werr_before,
            "width_rel_err should drop for thin fit: before={werr_before:.3}, after={werr_after:.3}, bias_after={bias_after:.3}"
        );
        assert!(
            metrics.soft_iou + 0.005 >= iou_before,
            "soft_iou must not regress when expanding thin stroke"
        );
    }

    #[test]
    fn regression_formal_h3_suppresses_parallel_edge_sliver_duplicate_stroke() {
        // 构造小篆「水」类三竖笔目标墨迹（中竖 + 左竖 + 右竖），但把先验右竖微偏 7px 制造平行边缘残差带。
        // 正书在已达先验笔数时，H3 不应沿边缘残差带滋生第 4 条平行重笔导致 topology_count_ok=false。
        let ws = 128usize;
        let mut target = vec![0.0f32; ws * ws];
        let bars = [
            (34usize, 43usize, 28usize, 98usize),
            (59, 69, 14, 114),
            (86, 96, 28, 98),
        ];
        for &(x0, x1, y0, y1) in &bars {
            for y in y0..y1 {
                for x in x0..x1 {
                    target[y * ws + x] = 0.92;
                }
            }
        }
        let mk_v = |idx: usize, x: f32, y0: f32, y1: f32| {
            let pts: Vec<_> = (0..9)
                .map(|i| {
                    let t = i as f32 / 8.0;
                    mk_pt(x, y0 + (y1 - y0) * t, 0.72)
                })
                .collect();
            let mut st = mk_stroke(pts);
            st.stroke_index = idx;
            st.kind = StrokeKind::Shu;
            st.brush_size_px = 10.0;
            st
        };
        let prior = vec![
            mk_v(0, 64.0, 14.0, 114.0),
            mk_v(1, 38.5, 28.0, 98.0),
            mk_v(2, 84.0, 28.0, 98.0), // 故意相对目标右竖 (91.0) 左偏 7px 制造平行残差条
        ];
        let field = TargetField::new(&target, ws);
        let stats = compute_ink_image_stats(&target, ws);
        let sel =
            select_best_topology_hypothesis(&prior, &prior, &target, &field, stats, ws, "zhuanshu");
        assert_eq!(
            sel.strokes.len(),
            prior.len(),
            "zhuanshu formal glyph must not spawn parallel duplicate stroke from edge sliver (src={}, got={})",
            sel.topology_source,
            sel.strokes.len()
        );
    }

    #[test]
    fn regression_pruning_never_drops_multi_stroke_char_below_prior() {
        // 对「山」「三」「永」等多笔字，Step 4b 并轨冗余剪枝不得将笔数剪到低于先验笔数
        for (ch, expected_min) in [('山', 3usize), ('三', 3usize), ('永', 5usize)] {
            let ws = 128usize;
            let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
                text: ch.to_string(),
                script: "kaishu".into(),
                master: Some("ouyang_xun".into()),
                canvas_w: ws as f32,
                canvas_h: ws as f32,
                layout_mode: Some("single_char".into()),
                char_size_px: Some(92.0),
                seed: 42,
                ..PlanCalligraphyStrokesRequest::default()
            });
            let prior_strokes = plan
                .characters
                .first()
                .map(|c| c.strokes.clone())
                .unwrap_or_default();
            assert!(
                prior_strokes.len() >= expected_min,
                "char {} expected >= {} prior strokes, got {}",
                ch,
                expected_min,
                prior_strokes.len()
            );

            let mat = FittedMaterialParams::default();
            let ink = render_strokes_to_ink_map(&prior_strokes, &mat, ws as u32, 42);
            let mut rgba = vec![245u8; ws * ws * 4];
            for i in 0..(ws * ws) {
                let v = ((1.0 - ink[i].clamp(0.0, 1.0)) * 242.0).round() as u8;
                rgba[i * 4] = v;
                rgba[i * 4 + 1] = v;
                rgba[i * 4 + 2] = v;
                rgba[i * 4 + 3] = 255;
            }
            let cfg = FitCalligraphyConfig {
                script: "kaishu".into(),
                master_hint: None,
                layout_mode: "single_char".into(),
                script_variant: "auto".into(),
                work_size_px: 128,
                inner_passes: 2,
                seed: 42,
                enable_multires_pyramid: false,
            };
            let res = fit_calligraphy_plate(&rgba, ws as u32, ws as u32, &ch.to_string(), &cfg);
            let got = res.characters[0].strokes.len();
            assert!(
                got >= expected_min,
                "char {} pruning must not drop strokes below prior_cnt {} (got {})",
                ch,
                expected_min,
                got
            );
        }
    }

    #[test]
    fn regression_internal_white_ratio_cache_parity_and_invalidation() {
        let ws = 128usize;
        let mut ring = vec![0.0f32; ws * ws];
        for y in 24..104 {
            for x in 24..104 {
                if !(34..94).contains(&y) || !(34..94).contains(&x) {
                    ring[y * ws + x] = 0.9;
                }
            }
        }
        // 在顶边开一条 2px 细缝，触发 O(ws^2) 闭运算路径
        for y in 24..34 {
            ring[y * ws + 63] = 0.0;
            ring[y * ws + 64] = 0.0;
        }
        let r1 = compute_internal_white_ratio(&ring, ws);
        let r2 = compute_internal_white_ratio(&ring, ws);
        assert!((r1 - r2).abs() < 1e-6, "cached result must match exactly");
        assert!(
            r1 > 0.35,
            "hairline-gap ring must still detect interior white, got {}",
            r1
        );

        // 涂黑字肚后哈希变化必须失效缓存并返回接近 0
        for y in 34..94 {
            for x in 34..94 {
                ring[y * ws + x] = 0.9;
            }
        }
        let r_filled = compute_internal_white_ratio(&ring, ws);
        assert!(
            r_filled < 0.01,
            "modified ink buffer must invalidate cache and return ~0, got {}",
            r_filled
        );
    }
}

mod real_scene_regression_tests {
    use super::*;

    fn fill_rgb(
        buf: &mut [u8],
        w: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        rgb: [u8; 3],
    ) {
        for y in y0..y1 {
            for x in x0..x1 {
                let o = (y * w + x) * 4;
                buf[o] = rgb[0];
                buf[o + 1] = rgb[1];
                buf[o + 2] = rgb[2];
                buf[o + 3] = 255;
            }
        }
    }

    #[test]
    fn warm_sepia_paper_is_not_treated_as_cinnabar_seal() {
        let (w, h) = (180usize, 180usize);
        let mut rgba = vec![0u8; w * h * 4];
        fill_rgb(&mut rgba, w, 0, 0, w, h, [205, 165, 105]);
        // 黑色“十”字墨迹
        fill_rgb(&mut rgba, w, 80, 35, 100, 145, [22, 20, 18]);
        fill_rgb(&mut rgba, w, 35, 80, 145, 100, [22, 20, 18]);
        let plate = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        assert_eq!(
            plate.seal_pixels_removed, 0,
            "warm sepia paper must not be stripped as red seal, removed={}",
            plate.seal_pixels_removed
        );
        assert!(
            !plate.is_rubbing_inverted,
            "warm paper must stay light-paper polarity"
        );
        let ink_px = plate.ink_map.iter().filter(|&&v| v > 0.25).count();
        assert!(ink_px > 1200, "glyph ink should be preserved, got {ink_px}");
    }

    #[test]
    fn single_char_layout_keeps_border_touching_strokes() {
        let (w, h) = (160usize, 160usize);
        let mut rgba = vec![0u8; w * h * 4];
        // 深色拓本底 + 贴顶白横（触边主笔画）+ 内部独立白块
        fill_rgb(&mut rgba, w, 0, 0, w, h, [40, 40, 40]);
        fill_rgb(&mut rgba, w, 0, 0, w, 22, [235, 235, 230]);
        fill_rgb(&mut rgba, w, 60, 65, 100, 105, [235, 235, 230]);
        let plate_default = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
        let plate_single =
            preprocess_calligraphy_plate_for_layout(&rgba, w as u32, h as u32, "single_char");
        let top_band_sum =
            |p: &PreprocessedPlate| -> f32 { (0..22 * w).map(|i| p.ink_map[i]).sum() };
        let kept_default = top_band_sum(&plate_default);
        let kept_single = top_band_sum(&plate_single);
        assert!(
            kept_default < 20.0,
            "plate mode should strip detached edge intruder, got {kept_default}"
        );
        assert!(
            kept_single > 400.0,
            "single-char mode must keep border-touching stroke, got {kept_single}"
        );
    }

    #[test]
    fn single_edge_tight_crop_gets_safety_margin() {
        let (w, h) = (80usize, 80usize);
        let mut ink = vec![0.0f32; w * h];
        // 顶边触墨 + 字芯墨迹
        for x in 20..60 {
            ink[x] = 0.9; // y=0 top rim
        }
        for y in 25..55 {
            for x in 25..55 {
                ink[y * w + x] = 0.9;
            }
        }
        let rgba = vec![255u8; w * h * 4];
        let plate = PreprocessedPlate {
            width: w as u32,
            height: h as u32,
            paper_rgb: [244, 238, 224],
            is_rubbing_inverted: false,
            ink_map: ink,
            clean_rgba: rgba,
            seal_pixels_removed: 0,
        };
        let crop = CharCropBox {
            x: 0,
            y: 0,
            w: w as u32,
            h: h as u32,
            col: 0,
            row: 0,
        };
        let (_t_ink, _t_rgba, affine) = crop_and_resample_ink_aspect_preserving(&plate, crop, 128);
        assert!(
            affine.pad_y > 5.0 && affine.pad_x > 5.0,
            "a single touching edge must trigger 8% margin, pad=({}, {})",
            affine.pad_x,
            affine.pad_y
        );
    }

    #[test]
    fn noisy_rubbing_multicolumn_plate_splits_columns_without_blank_gaps() {
        let (w, h) = (620usize, 620usize);
        let mut ink = vec![0.12f32; w * h]; // 石花/纸纹底噪高于 0.10，列间隙无真正零值
        for col_x in [30usize, 230, 430] {
            for row_y in [40usize, 320] {
                for y in row_y..row_y + 100 {
                    for x in col_x..col_x + 100 {
                        // 做十字形，避免整块填满
                        if (x - col_x).abs_diff(50) < 12 || (y - row_y).abs_diff(50) < 12 {
                            ink[y * w + x] = 0.85;
                        }
                    }
                }
            }
        }
        let plate = PreprocessedPlate {
            width: w as u32,
            height: h as u32,
            paper_rgb: [48, 48, 46],
            is_rubbing_inverted: true,
            ink_map: ink,
            clean_rgba: vec![255u8; w * h * 4],
            seal_pixels_removed: 0,
        };
        let boxes = segment_plate_characters(&plate, "vertical_rtl", 6);
        assert_eq!(boxes.len(), 6, "must split 3 noisy columns into 6 glyphs");
        let max_w = boxes.iter().map(|b| b.w).max().unwrap_or(0);
        assert!(
            max_w < (w as u32) * 45 / 100,
            "columns were merged into full-width crops, max_w={max_w}"
        );
    }
}
