use super::*;

/// 由 `(r, g, b)` 列表拼 RGBA（alpha 恒 255）原始像素。
fn raw_from_colors(colors: &[[u8; 3]]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(colors.len() * 4);
    for c in colors {
        raw.extend_from_slice(&[c[0], c[1], c[2], 255]);
    }
    raw
}

/// `mask` 里等于 `value` 的像素数。
fn count_mask(mask: &[u8], value: u8) -> usize {
    mask.iter().filter(|&&v| v == value).count()
}

/// P-8：`wand_thresholds` 的 ΔE_max 标定值（分诊验收：t=0.25 → 0.1456，
#[test]
fn wand_thresholds_de_max_values() {
    let (de_max, de_in, de_out, de_max_sq) = wand_thresholds(0.25);
    assert!(
        (de_max - 0.1456).abs() < 1e-4,
        "t=0.25 时 ΔE_max 应为 0.1456，实测 {de_max}"
    );
    assert!(
        de_in < de_max && de_max < de_out,
        "应有 de_in < de_max < de_out：{de_in} < {de_max} < {de_out}"
    );
    assert!(
        (de_max_sq - de_max * de_max).abs() < 1e-6,
        "de_max² 应等于 de_max 的平方"
    );
    let (de_max, _, _, _) = wand_thresholds(0.45);
    assert!(
        (de_max - 0.3346).abs() < 1e-4,
        "t=0.45 时 ΔE_max 应为 0.3346，实测 {de_max}"
    );
}

/// P-8 链式生长：球内但隔着色阶跳变的区域不被选中。
#[test]
fn chain_stops_at_step_edge() {
    let a = [200u8, 180, 160];
    let b = [150u8, 130, 110];
    let (de_max, de_in, _, _) = wand_thresholds(0.35);
    let d_seed_b = oklaba_dist_sq(
        rgba_to_oklaba(b[0], b[1], b[2], 255),
        rgba_to_oklaba(a[0], a[1], a[2], 255),
    )
    .sqrt();
    assert!(
        d_seed_b <= de_in,
        "前置：B 应在 de_in 内（作核会是 255），d={d_seed_b}，de_in={de_in}"
    );
    assert!(
        d_seed_b > WAND_CHAIN_STEP_RATIO * de_max,
        "前置：步 A→B 应大于 de_step，d={d_seed_b}，de_step={}",
        WAND_CHAIN_STEP_RATIO * de_max
    );
    let w = 10usize;
    let h = 10usize;
    let mut colors = vec![a; w * h];
    for y in 0..h {
        for x in 5..w {
            colors[y * w + x] = b;
        }
    }
    let raw = raw_from_colors(&colors);
    let (mask, bbox) = magic_wand_scanline(&raw, w, h, 2, 5, 0.35, true);
    for y in 0..h {
        for x in 6..w {
            assert_eq!(
                mask[y * w + x],
                0,
                "右半 ({x},{y}) 应为 0（链式步限应拦住，不让洪水越过 1px 环）"
            );
        }
    }
    assert_eq!(bbox, [0, 0, 6, 10], "bbox 应只含左半 + 1px 环：{bbox:?}");
}

/// P-8 链式生长：步步可跨的平滑渐变应被填满（步限不能过紧）。
#[test]
fn chain_fills_smooth_gradient() {
    let a = [200u8, 180, 160];
    let c = [160u8, 140, 120];
    let w = 20usize;
    let mut colors = Vec::with_capacity(w);
    for i in 0..w {
        let t = i as f32 / (w - 1) as f32;
        colors.push([
            (a[0] as f32 + (c[0] as f32 - a[0] as f32) * t).round() as u8,
            (a[1] as f32 + (c[1] as f32 - a[1] as f32) * t).round() as u8,
            (a[2] as f32 + (c[2] as f32 - a[2] as f32) * t).round() as u8,
        ]);
    }
    let (de_max, de_in, _, _) = wand_thresholds(0.35);
    let de_step = WAND_CHAIN_STEP_RATIO * de_max;
    let seed_lab = rgba_to_oklaba(a[0], a[1], a[2], 255);
    let mut prev = seed_lab;
    for col in &colors {
        let lab = rgba_to_oklaba(col[0], col[1], col[2], 255);
        assert!(
            oklaba_dist_sq(lab, prev).sqrt() <= de_step,
            "前置：渐变每步应 ≤ de_step"
        );
        assert!(
            oklaba_dist_sq(lab, seed_lab).sqrt() <= de_in,
            "前置：渐变全部应在 de_in 内"
        );
        prev = lab;
    }
    let raw = raw_from_colors(&colors);
    let (mask, _) = magic_wand_scanline(&raw, w, 1, 0, 0, 0.35, true);
    assert!(
        mask.iter().all(|&v| v == 255),
        "平滑渐变应全被选中（255），实测 {mask:?}"
    );
}

/// P-8：链式生长不能漂出种子球——步步可跨、但远端超出 ΔE_max 的不选中。
#[test]
fn ball_caps_drift() {
    let a = [200u8, 180, 160];
    let c = [100u8, 80, 60];
    let w = 20usize;
    let mut colors = Vec::with_capacity(w);
    for i in 0..w {
        let t = i as f32 / (w - 1) as f32;
        colors.push([
            (a[0] as f32 + (c[0] as f32 - a[0] as f32) * t).round() as u8,
            (a[1] as f32 + (c[1] as f32 - a[1] as f32) * t).round() as u8,
            (a[2] as f32 + (c[2] as f32 - a[2] as f32) * t).round() as u8,
        ]);
    }
    let (de_max, _, de_out, _) = wand_thresholds(0.35);
    let de_step = WAND_CHAIN_STEP_RATIO * de_max;
    let seed_lab = rgba_to_oklaba(a[0], a[1], a[2], 255);
    let mut prev = seed_lab;
    for col in &colors {
        let lab = rgba_to_oklaba(col[0], col[1], col[2], 255);
        assert!(
            oklaba_dist_sq(lab, prev).sqrt() <= de_step,
            "前置：渐变每步应 ≤ de_step"
        );
        prev = lab;
    }
    let last_lab = rgba_to_oklaba(c[0], c[1], c[2], 255);
    assert!(
        oklaba_dist_sq(last_lab, seed_lab).sqrt() > de_out,
        "前置：末端应在 de_out 外"
    );
    let raw = raw_from_colors(&colors);
    let (mask, _) = magic_wand_scanline(&raw, w, 1, 0, 0, 0.35, true);
    let (_, de_in, _, _) = wand_thresholds(0.35);
    let mut expect_full = 0usize;
    for col in &colors {
        let d = oklaba_dist_sq(rgba_to_oklaba(col[0], col[1], col[2], 255), seed_lab).sqrt();
        if d <= de_in {
            expect_full += 1;
        }
    }
    assert_eq!(
        count_mask(&mask, 255),
        expect_full,
        "mask==255 的个数应等于 d_seed ≤ de_in 的个数：{mask:?}"
    );
    let first_non_core = colors
        .iter()
        .position(|col| {
            oklaba_dist_sq(rgba_to_oklaba(col[0], col[1], col[2], 255), seed_lab).sqrt() > de_max
        })
        .expect("前置：渐变末端应超出 ΔE_max");
    for (i, &v) in mask.iter().enumerate() {
        if i > first_non_core {
            assert_eq!(v, 0, "环外像素 ({i}) 不应被选中（洪水已在环处停下）");
        }
    }
    assert_eq!(mask[w - 1], 0, "最远端（d_seed 超出 ΔE_max）不应被选中");
}

/// P-8 链式生长：上下行扫描的游程首像素，父色必须是核像素。
#[test]
fn chain_run_start_parent_must_be_core() {
    let a = [200u8, 180, 160];
    let b = [150u8, 130, 110];
    let w = 12usize;
    let h = 12usize;
    let mut colors = vec![b; w * h];
    for y in 0..h {
        for x in 4..8 {
            colors[y * w + x] = a;
        }
    }
    let raw = raw_from_colors(&colors);
    let (mask, bbox) = magic_wand_scanline(&raw, w, h, 5, 6, 0.35, true);
    for y in 0..h {
        for x in 0..3 {
            assert_eq!(
                mask[y * w + x],
                0,
                "左侧 B 区 ({x},{y}) 应为 0（环列父色若取环像素会漏出）"
            );
        }
        for x in 9..w {
            assert_eq!(
                mask[y * w + x],
                0,
                "右侧 B 区 ({x},{y}) 应为 0（环列父色若取环像素会漏出）"
            );
        }
    }
    assert_eq!(
        bbox,
        [3, 0, 6, 12],
        "bbox 应只含竖带 + 两侧 1px 环：{bbox:?}"
    );
}

/// P-8：contiguous=false（全图色彩范围选取）不受链式步限影响。
#[test]
fn noncontiguous_ignores_chain() {
    let a = [200u8, 180, 160];
    let b = [150u8, 130, 110];
    let w = 10usize;
    let h = 10usize;
    let mut colors = vec![a; w * h];
    for y in 0..h {
        for x in 5..w {
            colors[y * w + x] = b;
        }
    }
    let raw = raw_from_colors(&colors);
    let (mask, _) = magic_wand_scanline(&raw, w, h, 2, 5, 0.35, false);
    assert!(
        mask.iter().all(|&v| v == 255),
        "非连通模式下球内像素应全被选中（255），实测 {mask:?}"
    );
}

/// 报告问题 #6：Pass 2 目标笔数随面积缩放（`pass2_target`）。
#[test]
fn pass2_target_scales_with_area() {
    let report = pass2_target(1620.0 * 1920.0, 0.55, 3.5, 26.0);
    assert!(
        report > 400,
        "报告参数下 Pass 2 目标应远大于旧 84，实测 {report}"
    );
    let small = pass2_target(400.0 * 300.0, 0.55, 3.5, 15.0);
    assert!(
        (40..=200).contains(&small),
        "小画布下目标应与旧量级相近，实测 {small}"
    );
    assert!(
        report > 4 * small,
        "目标应随面积显著增长：报告 {report} vs 小画布 {small}"
    );
    assert_eq!(pass2_target(100.0, 0.0, 3.5, 26.0), 40);
    assert_eq!(pass2_target(1.0e8, 1.0, 3.5, 4.0), 3000);
}

/// 报告问题 #6：等明度行走在环形切向场上应弯曲（锚点偏离首尾弦），而非直线。
#[test]
fn iso_walk_curves_on_circular_field() {
    let tangent = |x: f64, y: f64| -> Option<(f64, f64)> {
        let r = (x * x + y * y).sqrt();
        if r < 1e-9 {
            return None;
        }
        Some((-y / r, x / r))
    };
    let walk = trace_iso_walk(
        tangent,
        (1.0, 0.0),
        (50.0, 0.0),
        (0.0, 1.0),
        60.0,
        8,
        (-200.0, -200.0, 200.0, 200.0),
    );
    assert!(walk.len() >= 10, "行走应有足够点数，实测 {}", walk.len());
    let (ax, ay) = walk[0];
    let (bx, by) = *walk.last().unwrap();
    let (px, py) = walk[walk.len() / 2];
    let chord = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
    let dev = ((bx - ax) * (py - ay) - (by - ay) * (px - ax)).abs() / chord.max(1e-9);
    assert!(dev > 5.0, "环向场上行走锚点应偏离首尾弦，实测偏离 {dev}");
    assert!(
        walk.iter()
            .all(|&(x, y)| (-200.0..=200.0).contains(&x) && (-200.0..=200.0).contains(&y)),
        "行走不应出 bbox"
    );
}

/// 平坦场（切向恒 None）下行走应退化为沿回退方向的直线、长度精确。
#[test]
fn iso_walk_flat_field_is_straight() {
    let walk = trace_iso_walk(
        |_, _| None,
        (0.0, 1.0),
        (0.0, 0.0),
        (0.0, 1.0),
        80.0,
        8,
        (-200.0, -200.0, 200.0, 200.0),
    );
    assert_eq!(walk.len(), 17);
    assert!((walk[0].0).abs() < 1e-9 && (walk[0].1 + 80.0).abs() < 1e-9);
    assert!((walk[16].0).abs() < 1e-9 && (walk[16].1 - 80.0).abs() < 1e-9);
    assert!(walk.iter().all(|&(x, _)| x.abs() < 1e-9));
}

/// 报告问题 #6：平坦回退方向的旋转正确（黄金角散布的前提）。
#[test]
fn rotate_dir_quarter_turns() {
    let (x, y) = rotate_dir((1.0, 0.0), std::f64::consts::FRAC_PI_2);
    assert!((x - 0.0).abs() < 1e-9 && (y - 1.0).abs() < 1e-9);
    let (x, y) = rotate_dir((0.0, 1.0), std::f64::consts::PI);
    assert!((x - 0.0).abs() < 1e-9 && (y + 1.0).abs() < 1e-9);
    let mut angs: Vec<f64> = (0..32)
        .map(|i| (i as f64 * 2.399_963_229_728_653_5) % (2.0 * std::f64::consts::PI))
        .collect();
    angs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut max_gap = 0.0f64;
    for w in angs.windows(2) {
        max_gap = max_gap.max(w[1] - w[0]);
    }
    max_gap = max_gap.max(angs[0] + 2.0 * std::f64::consts::PI - angs[31]);
    assert!(
        max_gap < std::f64::consts::PI,
        "黄金角 32 笔方向应散开，最大角隙 {max_gap}"
    );
}

/// `polyline_point_at` 按弧长插值：L 形折线 (0,0)-(10,0)-(10,10) 上，
#[test]
fn polyline_point_at_arc_length() {
    let walk = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
    let (x, y) = polyline_point_at(&walk, 0.5);
    assert!(
        (x - 10.0).abs() < 1e-9 && y.abs() < 1e-9,
        "u=0.5 应为拐点，实测 ({x},{y})"
    );
    let (x, y) = polyline_point_at(&walk, 0.75);
    assert!(
        (x - 10.0).abs() < 1e-9 && (y - 5.0).abs() < 1e-9,
        "u=0.75 应为 (10,5)，实测 ({x},{y})"
    );
    let (x, y) = polyline_point_at(&walk, 0.0);
    assert!(x.abs() < 1e-9 && y.abs() < 1e-9);
    let (x, y) = polyline_point_at(&walk, 1.0);
    assert!((x - 10.0).abs() < 1e-9 && (y - 10.0).abs() < 1e-9);
}
