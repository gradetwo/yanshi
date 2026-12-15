//! 智能填色、混色、罩染与边缘柔化工具（由 `tools_smart.rs` 拆分）。

use super::*;

pub(in crate::tools) fn write_smart_fill(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let (layer_id, clip_sel) = prepare_smart_layer(ctx, args)?;

    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(15.0);
    let fill_direction_deg = args
        .get("fill_direction")
        .and_then(Value::as_f64)
        .unwrap_or(-30.0); // 人类自然角度，非 0°
    let direction_jitter = args
        .get("direction_jitter")
        .and_then(Value::as_f64)
        .unwrap_or(8.0);
    let mode = optional_str(args, "mode").unwrap_or_else(|| "hatch".to_owned());
    let color = args
        .get("color")
        .cloned()
        .unwrap_or(json!([0.0, 0.0, 0.0, 1.0]));
    let clip_to_shape = args
        .get("clip_to_shape")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "smart_fill 缺少必填参数 shape".to_owned())
    })?;
    let parsed = parse_smart_shape(shape, "smart_fill")?;
    if clip_bbox_early_out(
        ctx,
        &clip_sel,
        (
            parsed.bbox.0,
            parsed.bbox.1,
            parsed.bbox.2 - parsed.bbox.0,
            parsed.bbox.3 - parsed.bbox.1,
        ),
    ) {
        return Ok(json!({
            "ok": true,
            "clipped_out": true,
            "note": "形状包围盒与 clip_to_selection 无交集，未生成笔触",
        }));
    }
    let shape_type = parsed.outer.kind_str();
    let poly_pts: Vec<(f64, f64)> = parsed.outer.polygon_points();
    let (bx0, by0, bx1, by1): (f64, f64, f64, f64) = parsed.bbox;

    let point_in_shape = |px: f64, py: f64| -> bool { parsed.contains(px, py) };

    let _ray_shape_intersect = |ox: f64, oy: f64, dx: f64, dy: f64| -> Vec<f64> {
        let mut ts: Vec<f64> = Vec::new();
        match shape_type {
            "rect" => {
                let edges = [
                    ((bx0, by0), (bx1, by0)), // top
                    ((bx1, by0), (bx1, by1)), // right
                    ((bx1, by1), (bx0, by1)), // bottom
                    ((bx0, by1), (bx0, by0)), // left
                ];
                for ((x1, y1), (x2, y2)) in edges {
                    let denom = dx * (y2 - y1) - dy * (x2 - x1);
                    if denom.abs() < 1e-10 {
                        continue;
                    }
                    let _t = ((x1 - ox) * (y2 - y1) - (y1 - oy) * (x2 - x1)) / denom;
                    let _u = ((x1 - ox) * dy - (y1 - oy) * dx) / denom;
                    let t2 = ((ox - x1) * (y1 - y2) - (oy - y1) * (x1 - x2))
                        / (dx * (y1 - y2) - dy * (x1 - x2));
                    if t2.abs() < 1e-10 {
                        continue;
                    }
                    let tt = ((x1 - ox) * (y1 - y2) - (y1 - oy) * (x1 - x2))
                        / (dx * (y1 - y2) - dy * (x1 - x2));
                    let uu =
                        -((dx * (y1 - oy) - dy * (x1 - ox)) / (dx * (y1 - y2) - dy * (x1 - x2)));
                    if (-1e-9..=1.0 + 1e-9).contains(&uu) {
                        ts.push(tt);
                    }
                }
            }
            "circle" => {
                let cx = (bx0 + bx1) / 2.0;
                let cy = (by0 + by1) / 2.0;
                let r = (bx1 - bx0) / 2.0;
                let ocx = ox - cx;
                let ocy = oy - cy;
                let a = dx * dx + dy * dy;
                let b = 2.0 * (ocx * dx + ocy * dy);
                let c = ocx * ocx + ocy * ocy - r * r;
                let disc = b * b - 4.0 * a * c;
                if disc >= 0.0 {
                    let sq = disc.sqrt();
                    ts.push((-b - sq) / (2.0 * a));
                    ts.push((-b + sq) / (2.0 * a));
                }
            }
            "polygon" if poly_pts.len() >= 3 => {
                let n = poly_pts.len();
                for i in 0..n {
                    let (x1, y1) = poly_pts[i];
                    let (x2, y2) = poly_pts[(i + 1) % n];
                    let denom = dx * (y1 - y2) - dy * (x1 - x2);
                    if denom.abs() < 1e-10 {
                        continue;
                    }
                    let tt = ((x1 - ox) * (y1 - y2) - (y1 - oy) * (x1 - x2)) / denom;
                    let uu = -((dx * (y1 - oy) - dy * (x1 - ox)) / denom);
                    if (-1e-9..=1.0 + 1e-9).contains(&uu) {
                        ts.push(tt);
                    }
                }
            }
            _ => {}
        }
        ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut dedup: Vec<f64> = Vec::new();
        for t in ts {
            if dedup
                .last()
                .is_none_or(|last: &f64| (t - *last).abs() > 1e-6)
            {
                dedup.push(t);
            }
        }
        dedup
    };

    struct XorShift64(u64);
    impl XorShift64 {
        fn next_f64(&mut self) -> f64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            ((x >> 11) as f64) / ((1u64 << 53) as f64)
        }
        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next_f64()
        }
        fn gaussian(&mut self) -> f64 {
            (self.next_f64() + self.next_f64() + self.next_f64()) / 3.0 * 2.0 - 1.0
        }
    }
    let seed = ((bx0 * 73856093.0 + by0 * 19349663.0 + bx1 * 83492791.0) as u64)
        .wrapping_add(0x9E3779B97F4A7C15);
    let mut rng = XorShift64(seed.max(1));

    let (def_tremor, def_breath, def_pshape, def_taper, def_push) = match mode.as_str() {
        "cross_hatch" => (0.05, 0.06, 0.35, 0.5, 0.05),
        "contour" => (0.04, 0.10, 0.20, 0.45, 0.15),
        _ => (0.045, 0.08, 0.25, 0.20, 0.10), // hatch
    };
    let use_tremor = args
        .get("hand_tremor")
        .and_then(Value::as_f64)
        .unwrap_or(def_tremor);
    let use_breath = args
        .get("color_breath")
        .and_then(Value::as_f64)
        .unwrap_or(def_breath);
    let use_pshape = args
        .get("pressure_shape")
        .and_then(Value::as_f64)
        .unwrap_or(def_pshape);
    let use_taper = args
        .get("stroke_taper")
        .and_then(Value::as_f64)
        .unwrap_or(def_taper);
    let use_push = args
        .get("paint_push")
        .and_then(Value::as_f64)
        .unwrap_or(def_push);

    let (dir_field, _) = parse_direction_field(args, &parsed, fill_direction_deg);

    struct PlannedLine {
        points: Vec<(f64, f64)>,
        phase_offset: f32,
        opacity_scale: f32,
    }
    let mut planned: Vec<PlannedLine> = Vec::new();
    let radius = size / 2.0;
    let overshoot = if clip_to_shape {
        1.5 * radius
    } else {
        -0.3 * radius
    };

    let gen_hatch = |angle_offset: f64,
                     rng: &mut XorShift64,
                     out: &mut Vec<PlannedLine>,
                     opacity_scale: f32,
                     base_phase: f32| {
        let angle_rad = fill_direction_deg.to_radians();
        let dx = angle_rad.cos();
        let dy = angle_rad.sin();
        let nx = -dy;
        let ny = dx;

        let cx = (bx0 + bx1) / 2.0;
        let cy = (by0 + by1) / 2.0;
        let half_diag = ((bx1 - bx0).powi(2) + (by1 - by0).powi(2)).sqrt() / 2.0 + overshoot + size;

        let mut delta_theta = 0.0;
        let base_spacing = size * 0.7;
        let mut offset = -half_diag;
        let mut line_idx = 0usize;

        while offset <= half_diag {
            let jitter_now = rng.range(-direction_jitter, direction_jitter);
            delta_theta = 0.7 * delta_theta + 0.3 * jitter_now;
            let field_ang = dir_field.angle_at(cx + nx * offset, cy + ny * offset) + angle_offset;
            let la = (field_ang + delta_theta).to_radians();
            let ldx = la.cos();
            let ldy = la.sin();

            let spacing_jitter = 1.0 + rng.gaussian() * 0.12;
            let spacing = base_spacing * spacing_jitter;

            let line_cx = cx + nx * offset;
            let line_cy = cy + ny * offset;

            let step = (size / 2.0).max(2.0);
            let sample_extent = half_diag + overshoot;
            let mut current_seg: Vec<(f64, f64)> = Vec::new();
            let mut t = -sample_extent;
            while t <= sample_extent {
                let px = line_cx + ldx * t;
                let py = line_cy + ldy * t;
                if point_in_shape(px, py) {
                    current_seg.push((px, py));
                } else if !current_seg.is_empty() {
                    if current_seg.len() >= 2 {
                        let (sx, sy) = current_seg[0];
                        let (ex, ey) = current_seg[current_seg.len() - 1];
                        let mut ext_seg = Vec::with_capacity(current_seg.len() + 4);
                        ext_seg.push((sx - ldx * overshoot, sy - ldy * overshoot));
                        ext_seg.extend(current_seg.iter().cloned());
                        ext_seg.push((ex + ldx * overshoot, ey + ldy * overshoot));
                        let n = ext_seg.len();
                        let seg_len_est = {
                            let (x0, y0) = ext_seg[0];
                            let (x1, y1) = ext_seg[n - 1];
                            ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt()
                        };
                        let mut final_pts: Vec<(f64, f64)> = Vec::with_capacity(n);
                        for (pi, (px, py)) in ext_seg.iter().enumerate() {
                            let u = pi as f64 / (n - 1).max(1) as f64;
                            let camber = (std::f64::consts::PI * u).sin() * 0.015 * seg_len_est;
                            final_pts.push((px - ldy * camber, py + ldx * camber));
                        }
                        if out.len() % 2 == 1 {
                            final_pts.reverse();
                        }
                        out.push(PlannedLine {
                            points: final_pts,
                            phase_offset: base_phase + (out.len() as f32) * 0.618034,
                            opacity_scale,
                        });
                    }
                    current_seg.clear();
                }
                t += step;
            }
            if current_seg.len() >= 2 {
                let (sx, sy) = current_seg[0];
                let (ex, ey) = current_seg[current_seg.len() - 1];
                let mut ext_seg = Vec::with_capacity(current_seg.len() + 4);
                ext_seg.push((sx - ldx * overshoot, sy - ldy * overshoot));
                ext_seg.extend(current_seg.iter().cloned());
                ext_seg.push((ex + ldx * overshoot, ey + ldy * overshoot));
                let n = ext_seg.len();
                let seg_len_est = {
                    let (x0, y0) = ext_seg[0];
                    let (x1, y1) = ext_seg[n - 1];
                    ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt()
                };
                let mut final_pts: Vec<(f64, f64)> = Vec::with_capacity(n);
                for (pi, (px, py)) in ext_seg.iter().enumerate() {
                    let u = pi as f64 / (n - 1).max(1) as f64;
                    let camber = (std::f64::consts::PI * u).sin() * 0.015 * seg_len_est;
                    final_pts.push((px - ldy * camber, py + ldx * camber));
                }
                if out.len() % 2 == 1 {
                    final_pts.reverse();
                }
                out.push(PlannedLine {
                    points: final_pts,
                    phase_offset: base_phase + (out.len() as f32) * 0.618034,
                    opacity_scale,
                });
            }

            line_idx += 1;
            offset += spacing;
        }
        let _ = line_idx;
    };

    match mode.as_str() {
        "hatch" => {
            gen_hatch(0.0, &mut rng, &mut planned, 1.0, 0.0);
        }
        "cross_hatch" => {
            gen_hatch(0.0, &mut rng, &mut planned, 1.0, 0.0);
            gen_hatch(35.0, &mut rng, &mut planned, 0.75, 0.309);
        }
        "contour" => {
            match shape_type {
                "rect" => {
                    let mut inset = 0.0;
                    let _max_inset = (bx1 - bx0).min(bx1 - bx0).min(by1 - by0) / 2.0;
                    let max_in = (bx1 - bx0).min(by1 - by0) / 2.0;
                    let _ring_idx = 0usize;
                    while inset < max_in {
                        let x0 = bx0 + inset;
                        let y0 = by0 + inset;
                        let x1 = bx1 - inset;
                        let y1 = by1 - inset;
                        if x1 - x0 < size || y1 - y0 < size {
                            break;
                        }
                        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)];
                        let mid = corners.len() / 2;
                        for seg in [&corners[0..=mid], &corners[mid..]] {
                            if seg.len() >= 2 {
                                let pts: Vec<(f64, f64)> = seg.to_vec();
                                planned.push(PlannedLine {
                                    points: pts,
                                    phase_offset: (planned.len() as f32) * 0.618034,
                                    opacity_scale: 1.0,
                                });
                            }
                        }
                        inset += size * 0.68;
                    }
                }
                "circle" => {
                    let ccx = (bx0 + bx1) / 2.0;
                    let ccy = (by0 + by1) / 2.0;
                    let mut r = (bx1 - bx0) / 2.0;
                    while r > size / 2.0 {
                        let _n = 32;
                        for seg in 0..2 {
                            let a0 = seg as f64 * std::f64::consts::PI;
                            let a1 = (seg + 1) as f64 * std::f64::consts::PI + 0.1; // 重叠
                            let m = 16;
                            let pts: Vec<(f64, f64)> = (0..=m)
                                .map(|i| {
                                    let a = a0 + (a1 - a0) * (i as f64) / (m as f64);
                                    (ccx + r * a.cos(), ccy + r * a.sin())
                                })
                                .collect();
                            planned.push(PlannedLine {
                                points: pts,
                                phase_offset: (planned.len() as f32) * 0.618034,
                                opacity_scale: 1.0,
                            });
                        }
                        r -= size * 0.68;
                    }
                }
                _ => {
                    gen_hatch(fill_direction_deg, &mut rng, &mut planned, 1.0, 0.0);
                }
            }
        }
        _ => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("smart_fill 不支持的 mode：{mode}（支持 hatch/cross_hatch/contour）")
            ))
        }
    }

    if planned.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "smart_fill 没有生成任何笔触：形状可能太小或完全在画布外".to_owned()
        ));
    }

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;

    for (li, line) in planned.iter().enumerate() {
        if line.points.len() < 2 {
            continue;
        }
        let n = line.points.len();
        let total_ms = 60.0 + (n as f64) * 8.0; // 基础时间
        let points: Vec<Value> = line
            .points
            .iter()
            .enumerate()
            .map(|(i, (x, y))| {
                let u = i as f64 / (n - 1).max(1) as f64;
                let t_ms = total_ms * (u * u * (3.0 - 2.0 * u));
                let col = match &color {
                    Value::Array(arr) if arr.len() >= 4 => {
                        let a = arr[3].as_f64().unwrap_or(1.0) * line.opacity_scale as f64;
                        json!([arr[0], arr[1], arr[2], a])
                    }
                    _ => color.clone(),
                };
                let _ = col;
                json!([x, y, 0.8, t_ms])
            })
            .collect();

        let _phase = line.phase_offset;
        let _li = li;

        let stroke_args = json!({
            "layer_id": layer_id,
            "brush": brush_name,
            "points": points,
            "size": size,
            "color": color,
            "hand_tremor": use_tremor,
            "color_breath": use_breath,
            "pressure_shape": use_pshape,
            "stroke_taper": use_taper,
            "paint_push": use_push,
            "preview": false,
            "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
        });

        match write_brush_stroke(ctx, &stroke_args) {
            Ok(_) => ok_count += 1,
            Err(e) => {
                fail_count += 1;
                if first_error.is_none() {
                    first_error = Some(format!("{e:?}"));
                }
            }
        }
    }

    let mut value = json!({
        "ok": fail_count == 0,
        "strokes": ok_count,
        "failed": fail_count,
        "mode": mode,
        "bbox": [bx0, by0, bx1, by1],
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_fill 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }
    Ok(value)
}

pub(in crate::tools) fn write_smart_blend(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let (layer_id, clip_sel) = prepare_smart_layer(ctx, args)?;

    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(15.0);
    let blend_direction_opt = args.get("blend_direction").and_then(Value::as_f64); // 缺省 0 = 从左到右（解析形状后，若传了 guides 则取其平均角）

    let parse_color = |v: Option<&Value>| -> [f32; 4] {
        match v {
            Some(Value::Array(arr)) => [
                arr.first().and_then(Value::as_f64).unwrap_or(0.0) as f32,
                arr.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                arr.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                arr.get(3).and_then(Value::as_f64).unwrap_or(1.0) as f32,
            ],
            _ => [0.0, 0.0, 0.0, 1.0],
        }
    };
    let color_a = parse_color(args.get("color_a"));
    let color_b = parse_color(args.get("color_b"));
    if args.get("color_a").is_none() || args.get("color_b").is_none() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "smart_blend 缺少必填参数 color_a / color_b".to_owned()
        ));
    }

    use yanshi_render::color::{linear_to_srgb, srgb_to_linear};
    /// 在 OKLab 感知均匀空间插值（利用数学性质：在立方根 LMS 空间线性插值
    pub(super) fn lerp_oklab(rgba_a: [f32; 4], rgba_b: [f32; 4], t: f32) -> [f32; 4] {
        let t = t.clamp(0.0, 1.0);
        let to_lms = |rgb: [f32; 4]| -> [f32; 3] {
            let r = srgb_to_linear(rgb[0]);
            let g = srgb_to_linear(rgb[1]);
            let b = srgb_to_linear(rgb[2]);
            let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b)
                .max(0.0)
                .cbrt();
            let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.10739696 * b)
                .max(0.0)
                .cbrt();
            let s = (0.08830246 * r + 0.28171884 * g + 0.629_978_7 * b)
                .max(0.0)
                .cbrt();
            [l, m, s]
        };
        let lms_a = to_lms(rgba_a);
        let lms_b = to_lms(rgba_b);
        let l = lms_a[0] + (lms_b[0] - lms_a[0]) * t;
        let m = lms_a[1] + (lms_b[1] - lms_a[1]) * t;
        let s = lms_a[2] + (lms_b[2] - lms_a[2]) * t;
        let l3 = l * l * l;
        let m3 = m * m * m;
        let s3 = s * s * s;
        let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.23096993 * s3;
        let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
        let b = -0.00419609 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
        let a = rgba_a[3] + (rgba_b[3] - rgba_a[3]) * t;
        [
            linear_to_srgb(r),
            linear_to_srgb(g),
            linear_to_srgb(b),
            a.clamp(0.0, 1.0),
        ]
    }

    /// 黄金分割准随机三角波抖动 [-1, 1]，打碎相邻排线的色阶断层
    #[inline]
    pub(super) fn golden_dither(stroke_idx: usize) -> f32 {
        let frac = ((stroke_idx as f32) * 0.618_034).fract();
        if frac < 0.5 {
            frac * 4.0 - 1.0
        } else {
            3.0 - frac * 4.0
        }
    }

    /// 点 (x,y) 在渐变方向上的归一化位置 t in [0,1]
    #[inline]
    pub(super) fn project_blend_t(
        x: f64,
        y: f64,
        cos_d: f64,
        sin_d: f64,
        pmin: f64,
        pmax: f64,
    ) -> f32 {
        let span = (pmax - pmin).max(1.0);
        (((x * cos_d + y * sin_d) - pmin) / span).clamp(0.0, 1.0) as f32
    }

    /// 正确的 time_ms：两头慢（dt/du 大）→ 中段快（dt/du 小），且单调递增
    #[inline]
    pub(super) fn blend_time_ms(u: f64, total_ms: f64) -> f64 {
        let tp = u + 0.15 * (std::f64::consts::TAU * u).sin();
        total_ms * tp.clamp(0.0, 1.0)
    }

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "smart_blend 缺少必填参数 shape".to_owned())
    })?;
    let parsed = parse_smart_shape(shape, "smart_blend")?;
    let shape_type = parsed.outer.kind_str();
    let poly_pts: Vec<(f64, f64)> = parsed.outer.polygon_points();
    let (bx0, by0, bx1, by1): (f64, f64, f64, f64) = parsed.bbox;

    let point_in_shape = |px: f64, py: f64| -> bool { parsed.contains(px, py) };

    let (dir_field, guides_mean) =
        parse_direction_field(args, &parsed, blend_direction_opt.unwrap_or(0.0));
    let blend_direction_deg = blend_direction_opt.unwrap_or_else(|| guides_mean.unwrap_or(0.0));

    struct XorShift64(u64);
    impl XorShift64 {
        fn next_f64(&mut self) -> f64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            ((x >> 11) as f64) / ((1u64 << 53) as f64)
        }
        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next_f64()
        }
        fn gaussian(&mut self) -> f64 {
            (self.next_f64() + self.next_f64() + self.next_f64()) / 3.0 * 2.0 - 1.0
        }
    }
    let seed = ((bx0 * 73856093.0 + by0 * 19349663.0 + bx1 * 83492791.0) as u64)
        .wrapping_add(0x9E3779B97F4A7C15);
    let mut rng = XorShift64(seed.max(1));

    let blend_rad = blend_direction_deg.to_radians();
    let cos_b = blend_rad.cos();
    let sin_b = blend_rad.sin();
    let (proj_min, proj_max): (f64, f64) = match shape_type {
        "rect" => {
            let corners = [(bx0, by0), (bx1, by0), (bx1, by1), (bx0, by1)];
            let mut mn = f64::INFINITY;
            let mut mx = f64::NEG_INFINITY;
            for (x, y) in corners {
                let p = x * cos_b + y * sin_b;
                mn = mn.min(p);
                mx = mx.max(p);
            }
            (mn, mx)
        }
        "circle" => {
            let ccx = (bx0 + bx1) / 2.0;
            let ccy = (by0 + by1) / 2.0;
            let r = (bx1 - bx0) / 2.0;
            let c = ccx * cos_b + ccy * sin_b;
            (c - r, c + r)
        }
        "polygon" => {
            let mut mn = f64::INFINITY;
            let mut mx = f64::NEG_INFINITY;
            for (x, y) in &poly_pts {
                let p = x * cos_b + y * sin_b;
                mn = mn.min(p);
                mx = mx.max(p);
            }
            if mn > mx {
                (0.0, 1.0)
            } else {
                (mn, mx)
            }
        }
        _ => (0.0, 1.0),
    };
    let gradient_span = (proj_max - proj_min).max(1.0);

    let radius = size / 2.0;
    let overshoot = 1.5 * radius;
    let direction_jitter = 8.0f64;

    let gen_lines =
        |angle_offset: f64, spacing: f64, rng: &mut XorShift64| -> Vec<Vec<(f64, f64)>> {
            let angle_rad = blend_direction_deg.to_radians();
            let nx = -angle_rad.sin();
            let ny = angle_rad.cos();
            let cx = (bx0 + bx1) / 2.0;
            let cy = (by0 + by1) / 2.0;
            let half_diag =
                ((bx1 - bx0).powi(2) + (by1 - by0).powi(2)).sqrt() / 2.0 + overshoot + size;

            let mut lines: Vec<Vec<(f64, f64)>> = Vec::new();
            let mut delta_theta = 0.0;
            let mut offset = -half_diag;
            while offset <= half_diag {
                let jitter_now = rng.range(-direction_jitter, direction_jitter);
                delta_theta = 0.7 * delta_theta + 0.3 * jitter_now;
                let line_cx = cx + nx * offset;
                let line_cy = cy + ny * offset;
                let la = (dir_field.angle_at(line_cx, line_cy) + angle_offset + delta_theta)
                    .to_radians();
                let ldx = la.cos();
                let ldy = la.sin();
                let sp = spacing * (1.0 + rng.gaussian() * 0.12);

                let step = (size / 2.0).max(2.0);
                let sample_extent = half_diag + overshoot;
                let mut current_seg: Vec<(f64, f64)> = Vec::new();
                let flush_seg = |seg: &mut Vec<(f64, f64)>, out: &mut Vec<Vec<(f64, f64)>>| {
                    if seg.len() >= 2 {
                        let (sx, sy) = seg[0];
                        let (ex, ey) = seg[seg.len() - 1];
                        let mut ext: Vec<(f64, f64)> = Vec::with_capacity(seg.len() + 2);
                        ext.push((sx - ldx * overshoot, sy - ldy * overshoot));
                        ext.extend(seg.iter().cloned());
                        ext.push((ex + ldx * overshoot, ey + ldy * overshoot));
                        let n = ext.len();
                        let (x0, y0) = ext[0];
                        let (x1, y1) = ext[n - 1];
                        let seg_len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
                        let mut pts: Vec<(f64, f64)> = Vec::with_capacity(n);
                        for (pi, (px, py)) in ext.iter().enumerate() {
                            let u = pi as f64 / (n - 1).max(1) as f64;
                            let camber = (std::f64::consts::PI * u).sin() * 0.015 * seg_len;
                            pts.push((px - ldy * camber, py + ldx * camber));
                        }
                        if out.len() % 2 == 1 {
                            pts.reverse();
                        }
                        out.push(pts);
                    }
                    seg.clear();
                };

                let mut t = -sample_extent;
                while t <= sample_extent {
                    let px = line_cx + ldx * t;
                    let py = line_cy + ldy * t;
                    if point_in_shape(px, py) {
                        current_seg.push((px, py));
                    } else if !current_seg.is_empty() {
                        flush_seg(&mut current_seg, &mut lines);
                    }
                    t += step;
                }
                flush_seg(&mut current_seg, &mut lines);
                offset += sp;
            }
            lines
        };

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    let mut stroke_seq = 0usize; // 全局笔序号（用于 golden_dither）

    let emit_stroke = |points_xy: &[(f64, f64)],
                       stroke_color: [f32; 4],
                       brush_size: f64,
                       paint_push: f64,
                       taper: f64,
                       breath: f64,
                       ctx: &mut ToolContext<'_>,
                       ok_count: &mut usize,
                       fail_count: &mut usize,
                       first_error: &mut Option<String>| {
        let n = points_xy.len();
        if n < 2 {
            return;
        }
        let total_ms = 60.0 + (n as f64) * 8.0;
        let points: Vec<Value> = points_xy
            .iter()
            .enumerate()
            .map(|(i, (x, y))| {
                let u = i as f64 / (n - 1).max(1) as f64;
                let t_ms = blend_time_ms(u, total_ms);
                json!([x, y, 0.8, t_ms])
            })
            .collect();
        let col = json!([
            stroke_color[0],
            stroke_color[1],
            stroke_color[2],
            stroke_color[3]
        ]);
        let stroke_args = json!({
            "layer_id": layer_id,
            "brush": brush_name,
            "points": points,
            "size": brush_size,
            "color": col,
            "hand_tremor": 0.045,
            "color_breath": breath,
            "pressure_shape": 0.25,
            "stroke_taper": taper,
            "paint_push": paint_push,
            "preview": false,
            "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
        });
        match write_brush_stroke(ctx, &stroke_args) {
            Ok(_) => *ok_count += 1,
            Err(e) => {
                *fail_count += 1;
                if first_error.is_none() {
                    *first_error = Some(format!("{e:?}"));
                }
            }
        }
    };

    let dither_amp = ((size * 0.3 * 0.85) / gradient_span).clamp(0.015, 0.08) as f32;

    let pass1_lines = gen_lines(72.0, size * 0.25, &mut rng);
    for line in &pass1_lines {
        let n = line.len();
        if n < 4 {
            continue;
        }
        let split1_end = ((n as f64) * 0.625) as usize;
        let split2_start = ((n as f64) * 0.375) as usize;
        let segments = [
            &line[0..split1_end.max(2)],
            &line[split2_start.min(n - 2)..],
        ];
        for seg in segments {
            if seg.len() < 2 {
                continue;
            }
            let mid = seg[seg.len() / 2];
            let raw_t = project_blend_t(mid.0, mid.1, cos_b, sin_b, proj_min, proj_max);
            let ss = raw_t * raw_t * (3.0 - 2.0 * raw_t);
            let base_t = 0.80 * raw_t + 0.20 * ss;
            let dither = golden_dither(stroke_seq) * dither_amp;
            let final_t = (base_t + dither).clamp(0.0, 1.0);
            let sc = lerp_oklab(color_a, color_b, final_t);
            emit_stroke(
                seg,
                sc,
                size,
                0.08,
                0.45,
                0.05,
                ctx,
                &mut ok_count,
                &mut fail_count,
                &mut first_error,
            );
            stroke_seq += 1;
        }
    }

    let pass2_lines = gen_lines(-25.0, size * 0.7, &mut rng);
    for line in &pass2_lines {
        let n = line.len();
        if n < 6 {
            continue;
        }
        let seg_len = n / 3;
        for s in 0..3 {
            let start = s * seg_len;
            let end = if s == 2 {
                n
            } else {
                (s + 1) * seg_len + seg_len / 2
            }; // 50% 重叠
            let end = end.min(n);
            if end - start < 2 {
                continue;
            }
            let seg = &line[start..end];
            let mid = seg[seg.len() / 2];
            let t = project_blend_t(mid.0, mid.1, cos_b, sin_b, proj_min, proj_max);
            let mut sc = lerp_oklab(color_a, color_b, t);
            sc[3] *= 0.45; // 半透明柔化
            emit_stroke(
                seg,
                sc,
                size * 1.35,
                0.38,
                0.35,
                0.04,
                ctx,
                &mut ok_count,
                &mut fail_count,
                &mut first_error,
            );
            stroke_seq += 1;
        }
    }

    let _ = stroke_seq;

    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_blend 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }

    let mut value = json!({
        "ok": fail_count == 0,
        "strokes": ok_count,
        "failed": fail_count,
        "pass1_lines": pass1_lines.len(),
        "pass2_lines": pass2_lines.len(),
        "bbox": [bx0, by0, bx1, by1],
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    Ok(value)
}

pub(in crate::tools) fn glaze_ellipse_q(
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    px: f64,
    py: f64,
) -> f64 {
    if rx <= 0.0 || ry <= 0.0 {
        return f64::INFINITY;
    }
    let nx = (px - cx) / rx;
    let ny = (py - cy) / ry;
    (nx * nx + ny * ny).sqrt()
}

pub(in crate::tools) fn glaze_ellipse_contains(
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    px: f64,
    py: f64,
) -> bool {
    glaze_ellipse_q(cx, cy, rx, ry, px, py) <= 1.0
}

pub(in crate::tools) fn glaze_ellipse_layer_radii(
    rx: f64,
    ry: f64,
    inset_px: f64,
) -> Option<(f64, f64)> {
    if rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    if (rx - ry).abs() < 1e-9 {
        let r = rx - inset_px;
        if r <= 0.0 {
            return None;
        }
        return Some((r, r));
    }
    let shrink = inset_px / rx.min(ry);
    if shrink >= 1.0 {
        return None;
    }
    let k = 1.0 - shrink;
    let out = (rx * k, ry * k);
    if out.0 <= 0.0 || out.1 <= 0.0 {
        None
    } else {
        Some(out)
    }
}

pub(in crate::tools) fn write_smart_glaze(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let (layer_id, clip_sel) = prepare_smart_layer(ctx, args)?;

    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "watercolor_glazing".to_owned());
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(15.0);
    let base_direction = args
        .get("fill_direction")
        .and_then(Value::as_f64)
        .unwrap_or(-30.0);
    let direction_jitter = args
        .get("direction_jitter")
        .and_then(Value::as_f64)
        .unwrap_or(8.0);
    let direction_rotate = args
        .get("direction_rotate")
        .and_then(Value::as_f64)
        .unwrap_or(12.0);
    let layers = args
        .get("layers")
        .and_then(Value::as_u64)
        .unwrap_or(3)
        .clamp(1, 8) as usize;

    let base_rgba: [f64; 4] = match args.get("color") {
        Some(Value::Array(arr)) => [
            arr.first().and_then(Value::as_f64).unwrap_or(0.0),
            arr.get(1).and_then(Value::as_f64).unwrap_or(0.0),
            arr.get(2).and_then(Value::as_f64).unwrap_or(0.0),
            arr.get(3).and_then(Value::as_f64).unwrap_or(1.0),
        ],
        _ => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "smart_glaze 缺少必填参数 color".to_owned()
            ))
        }
    };

    let avg_layer_opacity = if let Some(t) = args.get("target_opacity").and_then(Value::as_f64) {
        let tt = t.clamp(0.05, 0.95);
        1.0 - (1.0 - tt).powf(1.0 / layers as f64)
    } else {
        args.get("layer_opacity")
            .and_then(Value::as_f64)
            .unwrap_or(0.28)
            .clamp(0.02, 0.85)
    };
    const DAB_ACCUM_COMPENSATION: f64 = 3.8;

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "smart_glaze 缺少必填参数 shape".to_owned())
    })?;
    let parsed = parse_smart_shape(shape, "smart_glaze")?;
    if clip_bbox_early_out(
        ctx,
        &clip_sel,
        (
            parsed.bbox.0,
            parsed.bbox.1,
            parsed.bbox.2 - parsed.bbox.0,
            parsed.bbox.3 - parsed.bbox.1,
        ),
    ) {
        return Ok(json!({
            "ok": true,
            "clipped_out": true,
            "note": "形状包围盒与 clip_to_selection 无交集，未生成笔触",
        }));
    }
    let shape_type = parsed.outer.kind_str();
    let poly_pts: Vec<(f64, f64)> = parsed.outer.polygon_points();
    let ellipse_params: Option<(f64, f64, f64, f64)> = match &parsed.outer {
        PrimShape::Ellipse { cx, cy, rx, ry } => Some((*cx, *cy, *rx, *ry)),
        _ => None,
    };
    let glaze_pts: Vec<(f64, f64)> = match &parsed.outer {
        PrimShape::Path { rings, .. } => rings
            .iter()
            .max_by_key(|ring| ring.len())
            .cloned()
            .unwrap_or_default(),
        _ => poly_pts.clone(),
    };
    let (bx0, by0, bx1, by1): (f64, f64, f64, f64) = parsed.bbox;

    /// 多边形顶点向质心内缩 inset_px（消除多层罩染的死板叠边，
    pub(super) fn inset_polygon(pts: &[(f64, f64)], inset_px: f64) -> Vec<(f64, f64)> {
        if pts.is_empty() || inset_px.abs() < 1e-3 {
            return pts.to_vec();
        }
        let n = pts.len() as f64;
        let (sx, sy) = pts
            .iter()
            .fold((0.0, 0.0), |(ax, ay), &(x, y)| (ax + x, ay + y));
        let (cx, cy) = (sx / n, sy / n);
        pts.iter()
            .map(|&(x, y)| {
                let dx = x - cx;
                let dy = y - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > inset_px * 1.5 {
                    let scale = (dist - inset_px) / dist;
                    (cx + dx * scale, cy + dy * scale)
                } else {
                    (cx + dx * 0.35, cy + dy * 0.35)
                }
            })
            .collect()
    }

    /// Beer-Lambert 罩染色彩演进：后层更浓郁深邃（暗通道衰减更快，
    pub(super) fn evolve_glaze_color(
        base: [f64; 4],
        layer_idx: usize,
        total_layers: usize,
    ) -> [f64; 3] {
        if total_layers <= 1 || layer_idx == 0 {
            return [base[0], base[1], base[2]];
        }
        let tau = layer_idx as f64 / (total_layers - 1) as f64;
        let gamma = 1.0 + 0.28 * tau;
        let darken = 1.0 - 0.12 * tau;
        [
            (base[0].clamp(0.0, 1.0).powf(gamma) * darken).clamp(0.0, 1.0),
            (base[1].clamp(0.0, 1.0).powf(gamma) * darken).clamp(0.0, 1.0),
            (base[2].clamp(0.0, 1.0).powf(gamma) * darken).clamp(0.0, 1.0),
        ]
    }

    /// time_ms：两头慢（落笔/收笔）→ 中段快。
    #[inline]
    pub(super) fn glaze_time_ms(u: f64, total_ms: f64) -> f64 {
        let tp = u + 0.15 * (std::f64::consts::TAU * u).sin();
        total_ms * tp.clamp(0.0, 1.0)
    }

    const ANGLE_SWING: [f64; 8] = [0.0, 1.0, -0.618, 0.382, -1.15, 0.75, -0.35, 1.25];

    struct XorShift64(u64);
    impl XorShift64 {
        fn next_f64(&mut self) -> f64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            ((x >> 11) as f64) / ((1u64 << 53) as f64)
        }
        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next_f64()
        }
        fn gaussian(&mut self) -> f64 {
            (self.next_f64() + self.next_f64() + self.next_f64()) / 3.0 * 2.0 - 1.0
        }
    }
    let seed = ((bx0 * 73856093.0 + by0 * 19349663.0 + bx1 * 83492791.0) as u64)
        .wrapping_add(0x9E3779B97F4A7C15);
    let mut rng = XorShift64(seed.max(1));

    let weights: Vec<f64> = (0..layers)
        .map(|i| (1.0 - 0.12 * i as f64).max(0.4))
        .collect();
    let weight_mean: f64 = weights.iter().sum::<f64>() / layers as f64;

    let radius = size / 2.0;
    let overshoot = 1.5 * radius;
    let spacing = size * 0.62; // 加密间距，消除半透明排线之间的白缝

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    let mut layer_lines: Vec<usize> = Vec::new();
    let mut layer_alphas: Vec<f64> = Vec::new();

    for i in 0..layers {
        let target_layer_alpha = (avg_layer_opacity * weights[i] / weight_mean).clamp(0.02, 0.75);
        let rgb = evolve_glaze_color(base_rgba, i, layers);
        let layer_angle = base_direction + direction_rotate * ANGLE_SWING[i % ANGLE_SWING.len()];
        let inset_px = i as f64 * size * 0.18;

        let (lbx0, lby0, lbx1, lby1, lpoly): (f64, f64, f64, f64, Vec<(f64, f64)>) =
            match shape_type {
                "rect" => (
                    bx0 + inset_px,
                    by0 + inset_px,
                    bx1 - inset_px,
                    by1 - inset_px,
                    Vec::new(),
                ),
                "circle" => {
                    let ccx = (bx0 + bx1) / 2.0;
                    let ccy = (by0 + by1) / 2.0;
                    let r = (bx1 - bx0) / 2.0 - inset_px;
                    (ccx - r, ccy - r, ccx + r, ccy + r, Vec::new())
                }
                "ellipse" => match ellipse_params {
                    Some((ecx, ecy, erx, ery)) => {
                        match glaze_ellipse_layer_radii(erx, ery, inset_px) {
                            Some((lrx, lry)) => {
                                (ecx - lrx, ecy - lry, ecx + lrx, ecy + lry, Vec::new())
                            }
                            None => (0.0, 0.0, -1.0, -1.0, Vec::new()),
                        }
                    }
                    None => (0.0, 0.0, -1.0, -1.0, Vec::new()),
                },
                "polygon" | "path" => {
                    let ip = inset_polygon(&glaze_pts, inset_px);
                    if ip.len() < 3 {
                        (0.0, 0.0, -1.0, -1.0, Vec::new()) // 标记无效
                    } else {
                        let mut x0 = f64::MAX;
                        let mut y0 = f64::MAX;
                        let mut x1 = f64::MIN;
                        let mut y1 = f64::MIN;
                        for (px, py) in &ip {
                            x0 = x0.min(*px);
                            y0 = y0.min(*py);
                            x1 = x1.max(*px);
                            y1 = y1.max(*py);
                        }
                        (x0, y0, x1, y1, ip)
                    }
                }
                _ => (0.0, 0.0, -1.0, -1.0, Vec::new()),
            };
        if lbx1 <= lbx0 || lby1 <= lby0 {
            layer_lines.push(0);
            layer_alphas.push(0.0);
            continue;
        }

        let stroke_alpha = 1.0 - (1.0 - target_layer_alpha).powf(1.0 / DAB_ACCUM_COMPENSATION);
        let layer_color = json!([rgb[0], rgb[1], rgb[2], stroke_alpha]);

        let ccx = (lbx0 + lbx1) / 2.0;
        let ccy = (lby0 + lby1) / 2.0;
        let crad = (lbx1 - lbx0) / 2.0;
        let point_in = |px: f64, py: f64| -> bool {
            match shape_type {
                "rect" => px >= lbx0 && px <= lbx1 && py >= lby0 && py <= lby1,
                "circle" => (px - ccx).powi(2) + (py - ccy).powi(2) <= crad * crad,
                "ellipse" => {
                    let lrx = (lbx1 - lbx0) / 2.0;
                    let lry = (lby1 - lby0) / 2.0;
                    glaze_ellipse_contains(ccx, ccy, lrx, lry, px, py)
                }
                "polygon" | "path" => {
                    if lpoly.len() < 3 {
                        return px >= lbx0 && px <= lbx1 && py >= lby0 && py <= lby1;
                    }
                    let mut inside = false;
                    let n = lpoly.len();
                    let mut j = n - 1;
                    for k in 0..n {
                        let (xi, yi) = lpoly[k];
                        let (xj, yj) = lpoly[j];
                        let intersect = ((yi > py) != (yj > py))
                            && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
                        if intersect {
                            inside = !inside;
                        }
                        j = k;
                    }
                    inside
                }
                _ => false,
            }
        };

        let phase_shift = ((i as f64) * 0.6180339887).fract();
        let gen_lines = |angle_deg: f64, rng: &mut XorShift64| -> Vec<Vec<(f64, f64)>> {
            let angle_rad = angle_deg.to_radians();
            let nx = -angle_rad.sin();
            let ny = angle_rad.cos();
            let cx = (lbx0 + lbx1) / 2.0;
            let cy = (lby0 + lby1) / 2.0;
            let half_diag =
                ((lbx1 - lbx0).powi(2) + (lby0 - lby1).powi(2)).sqrt() / 2.0 + overshoot + size;
            let mut lines: Vec<Vec<(f64, f64)>> = Vec::new();
            let mut delta_theta = 0.0;
            let mut offset = -half_diag + phase_shift * spacing;
            while offset <= half_diag {
                let jitter_now = rng.range(-direction_jitter, direction_jitter);
                delta_theta = 0.7 * delta_theta + 0.3 * jitter_now;
                let la = (angle_deg + delta_theta).to_radians();
                let ldx = la.cos();
                let ldy = la.sin();
                let sp = spacing * (1.0 + rng.gaussian() * 0.12);
                let line_cx = cx + nx * offset;
                let line_cy = cy + ny * offset;

                let step = (size / 2.0).max(2.0);
                let sample_extent = half_diag + overshoot;
                let mut current_seg: Vec<(f64, f64)> = Vec::new();
                let flush_seg = |seg: &mut Vec<(f64, f64)>, out: &mut Vec<Vec<(f64, f64)>>| {
                    if seg.len() >= 2 {
                        let (sx, sy) = seg[0];
                        let (ex, ey) = seg[seg.len() - 1];
                        let mut ext: Vec<(f64, f64)> = Vec::with_capacity(seg.len() + 2);
                        ext.push((sx - ldx * overshoot, sy - ldy * overshoot));
                        ext.extend(seg.iter().cloned());
                        ext.push((ex + ldx * overshoot, ey + ldy * overshoot));
                        let n = ext.len();
                        let (x0, y0) = ext[0];
                        let (x1, y1) = ext[n - 1];
                        let seg_len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
                        let mut final_pts: Vec<(f64, f64)> = Vec::with_capacity(n);
                        for (pi, (px, py)) in ext.iter().enumerate() {
                            let u = pi as f64 / (n - 1).max(1) as f64;
                            let camber = (std::f64::consts::PI * u).sin() * 0.015 * seg_len;
                            final_pts.push((px - ldy * camber, py + ldx * camber));
                        }
                        if out.len() % 2 == 1 {
                            final_pts.reverse();
                        }
                        out.push(final_pts);
                    }
                    seg.clear();
                };
                let mut t = -sample_extent;
                while t <= sample_extent {
                    let px = line_cx + ldx * t;
                    let py = line_cy + ldy * t;
                    if point_in(px, py) {
                        current_seg.push((px, py));
                    } else if !current_seg.is_empty() {
                        flush_seg(&mut current_seg, &mut lines);
                    }
                    t += step;
                }
                flush_seg(&mut current_seg, &mut lines);
                offset += sp;
            }
            lines
        };

        let lines = gen_lines(layer_angle, &mut rng);

        let mut n_lines = 0usize;
        for line in &lines {
            if line.len() < 2 {
                continue;
            }
            n_lines += 1;
            let n = line.len();
            let total_ms = 60.0 + n as f64 * 8.0;
            let points: Vec<Value> = line
                .iter()
                .enumerate()
                .map(|(pi, (x, y))| {
                    let u = pi as f64 / (n - 1).max(1) as f64;
                    json!([x, y, 0.8, glaze_time_ms(u, total_ms)])
                })
                .collect();
            let stroke_args = json!({
                "layer_id": layer_id,
                "brush": brush_name,
                "points": points,
                "size": size,
                "color": layer_color,
                "hand_tremor": 0.04,
                "color_breath": 0.04,
                "pressure_shape": 0.15,
                "stroke_taper": 0.35,
                "paint_push": 0.0,
                "preview": false,
                "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
            });
            match write_brush_stroke(ctx, &stroke_args) {
                Ok(_) => ok_count += 1,
                Err(e) => {
                    fail_count += 1;
                    if first_error.is_none() {
                        first_error = Some(format!("{e:?}"));
                    }
                }
            }
        }
        layer_lines.push(n_lines);
        layer_alphas.push(stroke_alpha);
    }

    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_glaze 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }

    let mut value = json!({
        "ok": fail_count == 0,
        "strokes": ok_count,
        "failed": fail_count,
        "layers": layers,
        "layer_lines": layer_lines,
        "layer_dab_alphas": layer_alphas,
        "brush": brush_name,
        "bbox": [bx0, by0, bx1, by1],
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    Ok(value)
}

pub(in crate::tools) fn write_smart_edge_soften(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let (layer_id, clip_sel) = prepare_smart_layer(ctx, args)?;

    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(12.0)
        .clamp(2.0, 60.0);
    let soften_width = args
        .get("soften_width")
        .and_then(Value::as_f64)
        .unwrap_or(20.0)
        .clamp(2.0, 100.0);
    let strength = args
        .get("soften_strength")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.1, 1.0);
    let direction = optional_str(args, "soften_direction").unwrap_or_else(|| "both".to_owned());

    let color_opt: Option<[f32; 4]> = args.get("color").and_then(|v| v.as_array()).map(|arr| {
        [
            arr.first().and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(3).and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ]
    });

    let mut path_pts: Vec<(f64, f64)> = Vec::new();
    let mut closed = false;
    if let Some(ep) = args.get("edge_path").and_then(|v| v.as_array()) {
        for p in ep {
            if let Some(pair) = p.as_array() {
                if pair.len() >= 2 {
                    path_pts.push((
                        pair[0].as_f64().unwrap_or(0.0),
                        pair[1].as_f64().unwrap_or(0.0),
                    ));
                }
            }
        }
        if path_pts.len() >= 3 {
            let f = path_pts[0];
            let l = path_pts[path_pts.len() - 1];
            if (f.0 - l.0).hypot(f.1 - l.1) < 2.0 {
                closed = true;
                path_pts.pop(); // 去掉重复的闭合点
            }
        }
        if args.get("path_guide").is_some() {
            path_pts = apply_path_guide_xy(ctx, args, path_pts)?;
        }
    } else if let Some(shape) = args.get("shape") {
        let parsed = parse_smart_shape(shape, "smart_edge_soften")?;
        match &parsed.outer {
            PrimShape::Ellipse { cx, cy, rx, ry } => {
                let r = (rx + ry) / 2.0;
                let r = r.max(1.0);
                for k in 0..96 {
                    let a = (k as f64) / 96.0 * std::f64::consts::TAU;
                    path_pts.push((cx + r * a.cos(), cy + r * a.sin()));
                }
                closed = true;
            }
            PrimShape::Rect { x, y, w, h } => {
                path_pts = vec![(*x, *y), (x + w, *y), (x + w, y + h), (*x, y + h)];
                closed = true;
            }
            PrimShape::Polygon { points } => {
                for (px, py) in points {
                    path_pts.push((*px, *py));
                }
                closed = true;
            }
            PrimShape::Path {
                subpaths, rings, ..
            } => {
                let main = rings
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, ring)| ring.len())
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                if let Some(ring) = rings.get(main) {
                    path_pts = ring.clone();
                    closed = subpaths.get(main).map(|s| s.closed).unwrap_or(false);
                }
            }
        }
    } else {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "smart_edge_soften 需要 edge_path 或 shape 参数（二选一）".to_owned()
        ));
    }
    if path_pts.len() < 2 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "smart_edge_soften 的边缘路径至少需要 2 个点".to_owned()
        ));
    }

    let step = size * 0.45;
    let n_in = path_pts.len();
    let seg_count = if closed { n_in } else { n_in - 1 };
    let mut sampled: Vec<(f64, f64)> = vec![path_pts[0]];
    let mut since = 0.0; // 距上一个采样点的距离
    for s in 0..seg_count {
        let p0 = path_pts[s % n_in];
        let p1 = path_pts[(s + 1) % n_in];
        let dx = p1.0 - p0.0;
        let dy = p1.1 - p0.1;
        let len = dx.hypot(dy);
        if len < 1e-9 {
            continue;
        }
        let mut d = step - since;
        while d < len {
            let t = d / len;
            sampled.push((p0.0 + dx * t, p0.1 + dy * t));
            d += step;
        }
        let last_emit = d - step;
        since = if last_emit < 0.0 {
            since + len
        } else {
            len - last_emit
        };
    }
    let max_steps = optional_count(args, "max_steps")?.unwrap_or(400) as usize;
    let sampled: Vec<(f64, f64)> = if sampled.len() > max_steps && max_steps >= 2 {
        let stride = (sampled.len() as f64) / (max_steps as f64);
        (0..max_steps)
            .map(|k| sampled[((k as f64 * stride) as usize).min(sampled.len() - 1)])
            .collect()
    } else {
        sampled
    };
    let m = sampled.len();
    if m < 2 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            "smart_edge_soften 路径太短，无法重采样".to_owned()
        ));
    }

    let tangent_at = |i: usize| -> (f64, f64) {
        let p_prev = if closed {
            sampled[(i + m - 1) % m]
        } else {
            sampled[i.saturating_sub(1)]
        };
        let p_next = if closed {
            sampled[(i + 1) % m]
        } else {
            sampled[(i + 1).min(m - 1)]
        };
        let dx = p_next.0 - p_prev.0;
        let dy = p_next.1 - p_prev.1;
        let l = dx.hypot(dy).max(1e-9);
        (dx / l, dy / l)
    };
    let mut normals: Vec<(f64, f64)> = (0..m)
        .map(|i| {
            let (tx, ty) = tangent_at(i);
            (-ty, tx)
        })
        .collect();
    if closed {
        let (sx, sy) = sampled
            .iter()
            .fold((0.0, 0.0), |(ax, ay), &(x, y)| (ax + x, ay + y));
        let (cx, cy) = (sx / m as f64, sy / m as f64);
        for i in 0..m {
            let (px, py) = sampled[i];
            let (nx, ny) = normals[i];
            if nx * (px - cx) + ny * (py - cy) < 0.0 {
                normals[i] = (-nx, -ny);
            }
        }
    }
    let mut smooth_n: Vec<(f64, f64)> = vec![(0.0, 0.0); m];
    for i in 0..m {
        let at = |j: isize| -> (f64, f64) {
            if closed {
                normals[(i as isize + j).rem_euclid(m as isize) as usize]
            } else {
                normals[(i as isize + j).clamp(0, m as isize - 1) as usize]
            }
        };
        let (ax, ay) = at(-1);
        let (bx, by) = at(0);
        let (cx2, cy2) = at(1);
        let mx = (ax + bx + cx2) / 3.0;
        let my = (ay + by + cy2) / 3.0;
        let l = mx.hypot(my).max(1e-9);
        smooth_n[i] = (mx / l, my / l);
    }

    let dir_signs: Vec<f64> = match direction.as_str() {
        "outward" => vec![1.0],
        "inward" => vec![-1.0],
        _ => vec![1.0, -1.0],
    };

    /// 正确的 time_ms：两头慢 → 中段快，且单调递增（0.15 系数保证单调不倒流）
    #[inline]
    pub(super) fn edge_time_ms(u: f64, total_ms: f64) -> f64 {
        let tp = u + 0.15 * (std::f64::consts::TAU * u).sin();
        total_ms * tp.clamp(0.0, 1.0)
    }

    let total_ms = (m as f64 * 12.0).clamp(100.0, 5000.0);
    let relay_steps = (soften_width / 10.0).ceil().clamp(1.0, 3.0) as usize;

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;

    let emit = |points: Vec<Value>,
                brush_size: f64,
                paint_push: f64,
                pressure_shape: f64,
                taper: f64,
                breath: f64,
                ctx: &mut ToolContext<'_>,
                ok_count: &mut usize,
                fail_count: &mut usize,
                first_error: &mut Option<String>| {
        let mut stroke_args = json!({
            "layer_id": layer_id,
            "brush": brush_name,
            "points": points,
            "size": brush_size,
            "hand_tremor": 0.04,
            "color_breath": breath,
            "pressure_shape": pressure_shape,
            "stroke_taper": taper,
            "paint_push": paint_push,
            "preview": false,
            "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
        });
        if let Some(c) = color_opt {
            stroke_args["color"] = json!([c[0], c[1], c[2], c[3]]);
        }
        match write_brush_stroke(ctx, &stroke_args) {
            Ok(_) => *ok_count += 1,
            Err(e) => {
                *fail_count += 1;
                if first_error.is_none() {
                    *first_error = Some(format!("{e:?}"));
                }
            }
        }
    };

    for &dir_sign in &dir_signs {
        for i in 0..m {
            let (nx, ny) = (smooth_n[i].0 * dir_sign, smooth_n[i].1 * dir_sign);
            let (px, py) = sampled[i];
            let u = i as f64 / (m.max(2) - 1) as f64;
            let t0 = edge_time_ms(u, total_ms);
            for step_idx in 0..relay_steps {
                let inner_off = step_idx as f64 * 8.0;
                let outer_off = inner_off + soften_width / relay_steps as f64;
                let sx = px + nx * inner_off;
                let sy = py + ny * inner_off;
                let ex = px + nx * outer_off;
                let ey = py + ny * outer_off;
                let mx = sx + (ex - sx) * 0.5;
                let my = sy + (ey - sy) * 0.5;
                let points = vec![
                    json!([sx, sy, 0.35, t0]),
                    json!([mx, my, 0.75, t0 + 15.0]),
                    json!([ex, ey, 0.20, t0 + 35.0]),
                ];
                emit(
                    points,
                    size * (1.0 - 0.1 * step_idx as f64),
                    strength,
                    0.35,
                    0.35,
                    0.03,
                    ctx,
                    &mut ok_count,
                    &mut fail_count,
                    &mut first_error,
                );
            }
            if dir_sign > 0.0 {
                let j = if closed {
                    (i + 1) % m
                } else {
                    (i + 1).min(m - 1)
                };
                if j != i {
                    let dot = smooth_n[i].0 * smooth_n[j].0 + smooth_n[i].1 * smooth_n[j].1;
                    if dot < 0.94 {
                        let anx = (smooth_n[i].0 + smooth_n[j].0) / 2.0;
                        let any = (smooth_n[i].1 + smooth_n[j].1) / 2.0;
                        let al = anx.hypot(any).max(1e-9);
                        let (anx, any) = (anx / al, any / al);
                        let qx = (sampled[i].0 + sampled[j].0) / 2.0;
                        let qy = (sampled[i].1 + sampled[j].1) / 2.0;
                        let u2 = ((i as f64 + 0.5) / (m.max(2) - 1) as f64).min(1.0);
                        let t2 = edge_time_ms(u2, total_ms);
                        let ex2 = qx + anx * soften_width * 0.7;
                        let ey2 = qy + any * soften_width * 0.7;
                        let points = vec![
                            json!([qx, qy, 0.35, t2]),
                            json!([(qx + ex2) / 2.0, (qy + ey2) / 2.0, 0.7, t2 + 15.0]),
                            json!([ex2, ey2, 0.20, t2 + 35.0]),
                        ];
                        emit(
                            points,
                            size * 0.8,
                            strength * 0.8,
                            0.35,
                            0.35,
                            0.03,
                            ctx,
                            &mut ok_count,
                            &mut fail_count,
                            &mut first_error,
                        );
                    }
                }
            }
        }
    }

    {
        let chunk = 8usize;
        let mut c = 0usize;
        while c < m {
            let end = (c + chunk).min(m);
            if end - c < 2 {
                break;
            }
            let points: Vec<Value> = (c..end)
                .map(|k| {
                    let u = k as f64 / (m.max(2) - 1) as f64;
                    json!([sampled[k].0, sampled[k].1, 0.6, edge_time_ms(u, total_ms)])
                })
                .collect();
            emit(
                points,
                size * 0.5,
                strength * 0.45,
                0.2,
                0.3,
                0.03,
                ctx,
                &mut ok_count,
                &mut fail_count,
                &mut first_error,
            );
            if end == m {
                break;
            }
            c += chunk - 2; // 重叠 2 点，无缝衔接
        }
    }

    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_edge_soften 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }

    let mut value = json!({
        "ok": fail_count == 0,
        "strokes": ok_count,
        "failed": fail_count,
        "edge_points": m,
        "relay_steps": relay_steps,
        "soften_width": soften_width,
        "direction": direction,
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    Ok(value)
}
