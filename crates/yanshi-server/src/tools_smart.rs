//! **智能笔触工具**（9 个 `smart_*`）——**本仓最大的一族**（约 5000 行）。

use super::*;

fn require_smart_layer_alive(ctx: &mut ToolContext<'_>, layer_id: &str) -> Result<()> {
    let (alive, existing) = {
        let document = crate::tools::open_doc(ctx)?;
        let state = document.state();
        (
            state.layer_alive(layer_id),
            state
                .alive_layers()
                .iter()
                .map(|layer| layer.id.clone())
                .collect::<Vec<_>>(),
        )
    };
    if alive {
        return Ok(());
    }
    Err(crate::tools::err_detail!(
        ReferenceNotFound,
        format!(
            "图层 {layer_id} 不存在（smart_* 落笔前校验）⇒ 现有图层：{}",
            if existing.is_empty() {
                "（一个都没有）".to_string()
            } else {
                existing.join(", ")
            }
        )
    ))
}

fn set_inner_wait_for_render(ctx: &mut ToolContext<'_>, args: &Value) {
    ctx.set_wait_for_render(
        args.get("wait_for_render")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    );
}

fn prepare_smart_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<(String, String)> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    set_inner_wait_for_render(ctx, args);
    let clip_sel = optional_str(args, "clip_to_selection").unwrap_or_default();
    if !clip_sel.is_empty() {
        let _ = precompute_clip_mask(ctx, &clip_sel);
    }
    Ok((layer_id, clip_sel))
}

pub(super) fn write_smart_fill(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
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

pub(super) fn write_smart_blend(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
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

pub(super) fn glaze_ellipse_q(cx: f64, cy: f64, rx: f64, ry: f64, px: f64, py: f64) -> f64 {
    if rx <= 0.0 || ry <= 0.0 {
        return f64::INFINITY;
    }
    let nx = (px - cx) / rx;
    let ny = (py - cy) / ry;
    (nx * nx + ny * ny).sqrt()
}

pub(super) fn glaze_ellipse_contains(cx: f64, cy: f64, rx: f64, ry: f64, px: f64, py: f64) -> bool {
    glaze_ellipse_q(cx, cy, rx, ry, px, py) <= 1.0
}

pub(super) fn glaze_ellipse_layer_radii(rx: f64, ry: f64, inset_px: f64) -> Option<(f64, f64)> {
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

pub(super) fn write_smart_glaze(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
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

pub(super) fn write_smart_edge_soften(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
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

pub(super) struct TextureXorShift(pub(super) u64);
impl TextureXorShift {
    pub(super) fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 11) as f64) / ((1u64 << 53) as f64)
    }
    pub(super) fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }
    /// 近似高斯（与各 smart_* 内 `XorShift64::gaussian` 同实现：3 个 uniform 平均）。
    pub(super) fn gaussian(&mut self) -> f64 {
        (self.next_f64() + self.next_f64() + self.next_f64()) / 3.0 * 2.0 - 1.0
    }
}

#[derive(Clone, Copy)]
pub(super) struct TextureProfile {
    pub(super) len_mult: f64,         // 笔触长度倍数 m = L / size
    pub(super) jitter: f64,           // 网格抖动率 0..1
    pub(super) cluster: f64,          // 低频簇状聚集强度 0..1
    pub(super) scatter: f64,          // scatter_texture 参数
    pub(super) tremor: f64,           // hand_tremor 参数
    pub(super) base_alpha: f64,       // 建议最大不透明度（Alpha 永不超此值）
    pub(super) pair_offset_mult: f64, // ④ fold 偶极子：亮暗笔法向间距 = pair_offset_mult × size（其余材质 0.0）
    pub(super) dark_l_shift: f64,     // ④ fold 偶极子：暗笔明度偏移（其余材质 0.0）
    pub(super) light_l_shift: f64,    // ④ fold 偶极子：亮笔明度偏移（其余材质 0.0）
}

pub(super) fn get_texture_profile(texture_type: &str) -> TextureProfile {
    match texture_type {
        "canvas" => TextureProfile {
            len_mult: 3.5,
            jitter: 0.20,
            cluster: 0.0,
            scatter: 0.55,
            tremor: 0.015,
            base_alpha: 0.28,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        },
        "fabric" => TextureProfile {
            len_mult: 4.5,
            jitter: 0.30,
            cluster: 0.15,
            scatter: 0.50,
            tremor: 0.025,
            base_alpha: 0.30,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        },
        "skin" => TextureProfile {
            len_mult: 4.0,
            jitter: 0.65,
            cluster: 0.20,
            scatter: 0.90,
            tremor: 0.040,
            base_alpha: 0.22,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        },
        "wood" => TextureProfile {
            len_mult: 10.0,
            jitter: 0.45,
            cluster: 0.35,
            scatter: 0.45,
            tremor: 0.030,
            base_alpha: 0.35,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        },
        "fold" => TextureProfile {
            len_mult: 7.5, // 长条状，不能短
            jitter: 0.45,
            cluster: 0.25,
            scatter: 0.22, // 布褶连续柔和，飞白必须低
            tremor: 0.02,
            base_alpha: 0.35,
            pair_offset_mult: 0.85, // 法向偏移 0.85×size，紧贴暗沟旁形成高光脊
            dark_l_shift: -0.16,
            light_l_shift: 0.13,
        },
        _ /* "stone" */ => TextureProfile {
            len_mult: 3.0,
            jitter: 0.85,
            cluster: 0.65,
            scatter: 0.50,
            tremor: 0.070,
            base_alpha: 0.38,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        },
    }
}

pub(super) fn texture_target_strokes(
    shape_area: f64,
    density: f64,
    size: f64,
    profile: TextureProfile,
) -> (usize, f64) {
    let eta = 1.0 - 0.55 * profile.scatter;
    let tau = 0.05 + 0.50 * density.clamp(0.05, 1.0);
    let raw_n = (shape_area.max(1.0) * tau) / (eta * profile.len_mult * size * size).max(1e-9);
    let target_n = (raw_n.round() as usize).clamp(8, 240);
    let effective_size = if raw_n > 240.0 {
        size * (raw_n / 240.0).sqrt()
    } else {
        size
    };
    (target_n, effective_size)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_texture_seeds(
    rng: &mut TextureXorShift,
    profile: TextureProfile,
    bx0: f64,
    by0: f64,
    bx1: f64,
    by1: f64,
    target_n: usize,
    shape_area: f64,
    effective_size: f64,
    inside_shape: &dyn Fn(f64, f64) -> bool,
) -> Vec<(f64, f64)> {
    let bbox_area = (bx1 - bx0).max(1.0) * (by1 - by0).max(1.0);
    let accept_rate =
        (1.0 - 0.85 * profile.cluster).clamp(0.15, 1.0) * (shape_area / bbox_area).clamp(0.2, 1.0);
    let grid_cells = ((target_n as f64) / accept_rate).ceil().max(4.0);
    let step = (bbox_area / grid_cells).sqrt().max(effective_size);
    let cols = ((bx1 - bx0) / step).ceil().max(1.0) as usize;
    let rows = ((by1 - by0) / step).ceil().max(1.0) as usize;
    let phase_x = rng.range(0.0, std::f64::consts::TAU);
    let phase_y = rng.range(0.0, std::f64::consts::TAU);
    let freq = std::f64::consts::TAU / (bx1 - bx0).max(by1 - by0).max(32.0);
    let mut seeds = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let jx = (rng.next_f64() - 0.5) * profile.jitter;
            let jy = (rng.next_f64() - 0.5) * profile.jitter;
            let px = bx0 + (c as f64 + 0.5 + jx) * step;
            let py = by0 + (r as f64 + 0.5 + jy) * step;
            if !inside_shape(px, py) {
                continue;
            }
            if profile.cluster > 0.0 {
                let wave = 0.5 + 0.5 * ((px * freq + phase_x).sin() * (py * freq + phase_y).cos());
                let keep_prob = wave.max(1e-9).powf(2.0 * profile.cluster);
                if rng.next_f64() > keep_prob {
                    continue;
                }
            }
            seeds.push((px, py));
        }
    }
    seeds
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_texture_stroke_points(
    texture_type: &str,
    cx: f64,
    cy: f64,
    length: f64,
    main_angle: f64,
    knot_center: (f64, f64),
    idx: usize,
    is_block: bool,
    rng: &mut TextureXorShift,
    dir_field: Option<&DirectionField>,
) -> Vec<(f64, f64, f64)> {
    if is_block {
        let mut pts = Vec::with_capacity(5);
        let (mut x, mut y) = (cx, cy);
        let step = length / 4.0;
        for i in 0..5 {
            let u = i as f64 / 4.0;
            let p = 0.55 + 0.25 * (u * std::f64::consts::PI).sin();
            pts.push((x, y, p));
            let ang = rng.range(0.0, std::f64::consts::TAU);
            x += ang.cos() * step;
            y += ang.sin() * step;
        }
        return pts;
    }
    match texture_type {
        "canvas" => {
            let num_pts = 5usize;
            let mut pts = Vec::with_capacity(num_pts);
            let base_ang = if idx % 2 == 0 {
                0.0
            } else {
                std::f64::consts::FRAC_PI_2
            };
            let ang = base_ang + rng.gaussian() * 0.026;
            let (dx, dy) = (ang.cos(), ang.sin());
            for i in 0..num_pts {
                let t = (i as f64 / (num_pts - 1) as f64) - 0.5; // -0.5..0.5
                let p = 0.3 + 0.4 * (1.0 - (2.0 * t).abs()); // 0.3→0.7→0.3
                pts.push((cx + t * length * dx, cy + t * length * dy, p));
            }
            pts
        }
        "fabric" => {
            let num_pts = 5usize;
            let mut pts = Vec::with_capacity(num_pts);
            let base_ang = if idx % 5 == 0 {
                main_angle + std::f64::consts::FRAC_PI_2
            } else {
                main_angle
            };
            let ang = base_ang + rng.gaussian() * 0.08; // ≈ ±5°
            let (dx, dy) = (ang.cos(), ang.sin());
            let (nx, ny) = (dy, -dx);
            let bow = rng.gaussian() * length * 0.06;
            for i in 0..num_pts {
                let u = i as f64 / (num_pts - 1) as f64;
                let t = u - 0.5;
                let curve = (u * std::f64::consts::PI).sin() * bow;
                let p = 0.25 + 0.55 * (u * std::f64::consts::PI).sin(); // 0.25→0.8→0.25
                pts.push((
                    cx + t * length * dx + curve * nx,
                    cy + t * length * dy + curve * ny,
                    p,
                ));
            }
            pts
        }
        "skin" => {
            let num_pts = 5usize;
            let mut pts = Vec::with_capacity(num_pts);
            let base_ang = if idx % 2 == 0 { 0.6 } else { -0.6 } + rng.gaussian() * 0.4;
            let (mut x, mut y) = (cx, cy);
            let mut ang = base_ang;
            let step = length / num_pts as f64;
            for i in 0..num_pts {
                let u = i as f64 / (num_pts - 1) as f64;
                let p = 0.35 + 0.25 * (u * std::f64::consts::PI).sin();
                pts.push((x, y, p));
                ang += rng.gaussian() * 0.5;
                x += ang.cos() * step;
                y += ang.sin() * step;
            }
            pts
        }
        "wood" => {
            let num_wood_pts = 8usize;
            let mut pts = Vec::with_capacity(num_wood_pts);
            let (dx, dy) = (main_angle.cos(), main_angle.sin());
            let (nx, ny) = (-dy, dx);
            let (kx, ky) = knot_center;
            for i in 0..num_wood_pts {
                let u = i as f64 / (num_wood_pts - 1) as f64;
                let t = u - 0.5;
                let bx = cx + t * length * dx;
                let by = cy + t * length * dy;
                let dist_sq = (bx - kx).powi(2) + (by - ky).powi(2);
                let sigma_sq = (length * 0.8).powi(2).max(100.0);
                let sign = if (bx - kx) * nx + (by - ky) * ny >= 0.0 {
                    1.0
                } else {
                    -1.0
                };
                let deflect = sign * (length * 0.18) * (-dist_sq / sigma_sq).exp();
                let wave = (u * std::f64::consts::TAU + cx * 0.05).sin() * (length * 0.03);
                let p = 0.3 + 0.5 * (u * std::f64::consts::PI).sin();
                pts.push((bx + (deflect + wave) * nx, by + (deflect + wave) * ny, p));
            }
            pts
        }
        "fold" => {
            let angle_at = |x: f64, y: f64| -> f64 {
                dir_field
                    .map(|f| f.angle_at(x, y).to_radians())
                    .unwrap_or(main_angle)
            };
            let num_half = 4usize;
            let step = length / (2 * num_half) as f64;
            let mut fwd: Vec<(f64, f64)> = vec![(cx, cy)];
            let mut bwd: Vec<(f64, f64)> = Vec::with_capacity(num_half);
            let (mut fx, mut fy) = (cx, cy);
            let (mut bx, mut by) = (cx, cy);
            for _ in 0..num_half {
                let a1 = angle_at(fx, fy);
                let mx = fx + a1.cos() * step / 2.0;
                let my = fy + a1.sin() * step / 2.0;
                let a2 = angle_at(mx, my);
                fx += a2.cos() * step;
                fy += a2.sin() * step;
                fwd.push((fx, fy));
                let b1 = angle_at(bx, by);
                let mx2 = bx - b1.cos() * step / 2.0;
                let my2 = by - b1.sin() * step / 2.0;
                let b2 = angle_at(mx2, my2);
                bx -= b2.cos() * step;
                by -= b2.sin() * step;
                bwd.push((bx, by));
            }
            let mut all: Vec<(f64, f64)> = bwd.into_iter().rev().collect();
            all.extend(fwd);
            let n = all.len();
            let mut pts = Vec::with_capacity(n);
            for (i, (x, y)) in all.into_iter().enumerate() {
                let u = i as f64 / (n - 1).max(1) as f64;
                let p = 0.15 + 0.70 * (std::f64::consts::PI * u).sin();
                pts.push((x, y, p.clamp(0.0, 1.0)));
            }
            pts
        }
        _ /* "stone" */ => {
            let num_pts = 5usize;
            let mut pts = Vec::with_capacity(num_pts);
            let (mut x, mut y) = (cx, cy);
            let mut ang = rng.range(0.0, std::f64::consts::TAU);
            let step = length / (num_pts as f64 - 1.0);
            for i in 0..num_pts {
                let u = i as f64 / (num_pts - 1) as f64;
                let p = (0.85 * (1.0 - u * 0.8)).clamp(0.15, 0.95);
                pts.push((x, y, p));
                if i == 2 {
                    let turn =
                        rng.range(0.6, 1.2) * if rng.next_f64() > 0.5 { 1.0 } else { -1.0 };
                    ang += turn;
                } else {
                    ang += rng.gaussian() * 0.15;
                }
                x += ang.cos() * step;
                y += ang.sin() * step;
            }
            pts
        }
    }
}

pub(super) fn point_seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-12 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    ((px - (ax + t * dx)).powi(2) + (py - (ay + t * dy)).powi(2)).sqrt()
}

pub(super) struct PlannedTextureStroke {
    pub(super) points: Vec<(f64, f64, f64)>, // (x, y, pressure)，已做形状内缩过滤
    pub(super) size: f64,
    pub(super) scatter: f64,
    pub(super) tremor: f64,
    pub(super) color: [f64; 4],
}

pub(super) fn fold_dipole_colors(
    base_rgb: [f64; 3],
    profile: TextureProfile,
    is_macro: bool,
) -> ([f64; 4], [f64; 4]) {
    let (h, s, l) = rgb_to_hsl(base_rgb[0], base_rgb[1], base_rgb[2]);
    let (dr, dg, db) = hsl_to_rgb(
        h,
        (s * 1.05).min(1.0),
        (l + profile.dark_l_shift).clamp(0.0, 1.0),
    );
    let (lr, lg, lb) = hsl_to_rgb(h, s, (l + profile.light_l_shift).clamp(0.0, 1.0));
    let a_scale = if is_macro { 0.45 } else { 1.0 };
    let dark_a = (profile.base_alpha * a_scale).min(1.0);
    let light_a = (profile.base_alpha * 0.85 * a_scale).min(1.0);
    ([dr, dg, db, dark_a], [lr, lg, lb, light_a])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_texture_strokes(
    rng: &mut TextureXorShift,
    texture: &str,
    profile: TextureProfile,
    bx0: f64,
    by0: f64,
    bx1: f64,
    by1: f64,
    shape_area: f64,
    size: f64, // effective_size（已做大区域自适应）
    target_n: usize,
    base_rgb: [f64; 3],
    inside_shape: &dyn Fn(f64, f64) -> bool,
    inside_eroded: &dyn Fn(f64, f64, f64) -> bool,
    dir_field: Option<&DirectionField>,
) -> Vec<PlannedTextureStroke> {
    let mut seeds = collect_texture_seeds(
        rng,
        profile,
        bx0,
        by0,
        bx1,
        by1,
        target_n,
        shape_area,
        size,
        inside_shape,
    );
    for i in (1..seeds.len()).rev() {
        let j = (rng.next_f64() * (i + 1) as f64) as usize;
        seeds.swap(i, j);
    }
    seeds.truncate(target_n);
    let wood_angle = if (bx1 - bx0) >= (by1 - by0) {
        0.0
    } else {
        std::f64::consts::FRAC_PI_2
    };
    let fabric_angle = -30.0_f64.to_radians();
    let knot_center = (
        rng.range(bx0 + 0.2 * (bx1 - bx0), bx0 + 0.8 * (bx1 - bx0)),
        rng.range(by0 + 0.2 * (by1 - by0), by0 + 0.8 * (by1 - by0)),
    );
    let mut strokes = Vec::with_capacity(target_n);
    for (idx, &(cx, cy)) in seeds.iter().enumerate() {
        let is_macro = idx < (target_n / 5).max(1);
        let cur_size = if is_macro { size * 2.0 } else { size };
        let cur_len = cur_size
            * if is_macro {
                2.0
            } else {
                profile.len_mult * rng.range(0.75, 1.25)
            };
        let main_angle = if let Some(f) = dir_field {
            f.angle_at(cx, cy).to_radians()
        } else if texture == "wood" {
            wood_angle
        } else {
            fabric_angle
        };
        let is_block = texture == "stone" && !is_macro && idx % 5 == 4;
        let (stroke_len, cur_scatter) = if is_block {
            (cur_size * 2.0, 0.95)
        } else if is_macro {
            (cur_len, 0.90)
        } else {
            (cur_len, profile.scatter)
        };
        let raw_pts = build_texture_stroke_points(
            texture,
            cx,
            cy,
            stroke_len,
            main_angle,
            knot_center,
            idx,
            is_block,
            rng,
            dir_field,
        );
        if profile.pair_offset_mult > 0.0 && !is_block {
            let theta = main_angle;
            let (nx, ny) = (-theta.sin(), theta.cos());
            let (dx, dy) = (theta.cos(), theta.sin());
            let d = profile.pair_offset_mult * cur_size;
            let tang_shift = 0.15 * stroke_len;
            let (dark_c, light_c) = fold_dipole_colors(base_rgb, profile, is_macro);
            let dark_clipped: Vec<(f64, f64, f64)> = raw_pts
                .into_iter()
                .filter(|&(x, y, _)| inside_eroded(x, y, cur_size))
                .collect();
            if dark_clipped.len() >= 2 {
                strokes.push(PlannedTextureStroke {
                    points: dark_clipped,
                    size: cur_size,
                    scatter: cur_scatter,
                    tremor: profile.tremor,
                    color: dark_c,
                });
            }
            let (lcx, lcy) = (cx + d * nx + tang_shift * dx, cy + d * ny + tang_shift * dy);
            let light_raw = build_texture_stroke_points(
                texture,
                lcx,
                lcy,
                stroke_len,
                main_angle,
                knot_center,
                idx,
                false,
                rng,
                dir_field,
            );
            let light_clipped: Vec<(f64, f64, f64)> = light_raw
                .into_iter()
                .filter(|&(x, y, _)| inside_eroded(x, y, cur_size * 1.35))
                .collect();
            if light_clipped.len() >= 2 {
                strokes.push(PlannedTextureStroke {
                    points: light_clipped,
                    size: cur_size * 1.35,
                    scatter: cur_scatter,
                    tremor: profile.tremor,
                    color: light_c,
                });
            }
            continue;
        }
        let erosion = cur_size;
        let clipped: Vec<(f64, f64, f64)> = raw_pts
            .into_iter()
            .filter(|&(x, y, _)| inside_eroded(x, y, erosion))
            .collect();
        if clipped.len() < 2 {
            continue;
        }
        let is_highlight = !is_macro && idx % 5 == 3;
        let color = derive_stroke_color(
            rng,
            base_rgb,
            texture,
            is_highlight,
            is_macro,
            profile.base_alpha,
        );
        strokes.push(PlannedTextureStroke {
            points: clipped,
            size: cur_size,
            scatter: cur_scatter,
            tremor: profile.tremor,
            color,
        });
    }
    strokes
}

pub(super) fn write_smart_texture(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let (layer_id, clip_sel) = prepare_smart_layer(ctx, args)?;

    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(6.0)
        .clamp(1.0, 40.0);
    let density = args
        .get("density")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let texture_type = optional_str(args, "texture_type").unwrap_or_else(|| "stone".to_owned());
    let texture = match texture_type.as_str() {
        "canvas" | "fabric" | "skin" | "stone" | "wood" | "fold" => texture_type.clone(),
        _ => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                format!(
                    "texture_type 必须是 canvas/fabric/skin/stone/wood/fold，得到 {texture_type}"
                )
            ))
        }
    };

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_texture 缺少必填参数 shape".to_owned()
        )
    })?;
    let parsed = parse_smart_shape(shape, "smart_texture")?;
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
    if let PrimShape::Polygon { points } = &parsed.outer {
        if points.is_empty() {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "polygon 需要 points".to_owned()
            ));
        }
    }
    let (bx0, by0, bx1, by1): (f64, f64, f64, f64) = parsed.bbox;
    let inside_shape = |px: f64, py: f64| -> bool { parsed.contains(px, py) };
    let inside_eroded = |px: f64, py: f64, e: f64| -> bool {
        if !parsed.outer.contains(px, py) {
            return false;
        }
        if parsed.holes.iter().any(|h| h.contains(px, py)) {
            return false;
        }
        match &parsed.outer {
            PrimShape::Polygon { points } => {
                let n = points.len();
                for i in 0..n {
                    let (ax, ay) = points[i];
                    let (bx, by) = points[(i + 1) % n];
                    if point_seg_dist(px, py, ax, ay, bx, by) < e {
                        return false;
                    }
                }
                true
            }
            PrimShape::Ellipse { cx, cy, rx, ry } => {
                let rxe = rx - e;
                let rye = ry - e;
                if rxe <= 0.0 || rye <= 0.0 {
                    return false;
                }
                let dx = (px - cx) / rxe;
                let dy = (py - cy) / rye;
                dx * dx + dy * dy <= 1.0
            }
            PrimShape::Rect { x, y, w, h } => {
                px >= x + e && px <= x + w - e && py >= y + e && py <= y + h - e
            }
            PrimShape::Path { rings, .. } => {
                for ring in rings {
                    let n = ring.len();
                    if n < 2 {
                        continue;
                    }
                    for i in 0..n {
                        let (ax, ay) = ring[i];
                        let (bx, by) = ring[(i + 1) % n];
                        if point_seg_dist(px, py, ax, ay, bx, by) < e {
                            return false;
                        }
                    }
                }
                true
            }
        }
    };

    let shape_area: f64 = parsed.area();

    let mut base_rgb: [f64; 3] = match args.get("color") {
        Some(Value::String(s)) if s == "auto" => {
            sample_layer_average(ctx, &layer_id, bx0, by0, bx1, by1)?
        }
        Some(Value::Array(arr)) if arr.len() >= 3 => [
            arr[0].as_f64().unwrap_or(0.5),
            arr[1].as_f64().unwrap_or(0.5),
            arr[2].as_f64().unwrap_or(0.5),
        ],
        Some(_) => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "color 应为 [r,g,b] 数组或 \"auto\"".to_owned()
            ))
        }
        None => sample_layer_average(ctx, &layer_id, bx0, by0, bx1, by1)?,
    };
    if args
        .get("neutral")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        const NEUTRAL_RATIOS: [(f64, f64); 5] = [
            (0.235, 0.15),
            (0.353, 0.31),
            (0.502, 0.50),
            (0.667, 0.70),
            (0.824, 0.87),
        ];
        let g = (base_rgb[0] + base_rgb[1] + base_rgb[2]) / 3.0;
        let last = NEUTRAL_RATIOS.len() - 1;
        let ratio = if g <= NEUTRAL_RATIOS[0].0 {
            NEUTRAL_RATIOS[0].1
        } else if g >= NEUTRAL_RATIOS[last].0 {
            NEUTRAL_RATIOS[last].1
        } else {
            let mut r = NEUTRAL_RATIOS[last].1;
            for w in NEUTRAL_RATIOS.windows(2) {
                let (g0, r0) = w[0];
                let (g1, r1) = w[1];
                if g >= g0 && g <= g1 {
                    r = r0 + (r1 - r0) * ((g - g0) / (g1 - g0));
                    break;
                }
            }
            r
        };
        base_rgb = [
            base_rgb[0] * ratio,
            base_rgb[1] * ratio,
            base_rgb[2] * ratio,
        ];
    }

    let profile = get_texture_profile(&texture);
    let (target_n, effective_size) = texture_target_strokes(shape_area, density, size, profile);

    let seed = ((bx0 * 73856093.0 + by0 * 19349663.0 + bx1 * 83492791.0 + by1 * 29712150.0) as u64)
        .wrapping_add(0x9E3779B97F4A7C15);
    let mut rng = TextureXorShift(seed);

    let dir_field_opt: Option<DirectionField> =
        if args.get("direction_guides").is_some() || args.get("direction_from").is_some() {
            Some(parse_direction_field(args, &parsed, 0.0).0)
        } else {
            None
        };

    let plan = plan_texture_strokes(
        &mut rng,
        &texture,
        profile,
        bx0,
        by0,
        bx1,
        by1,
        shape_area,
        effective_size,
        target_n,
        base_rgb,
        &inside_shape,
        &inside_eroded,
        dir_field_opt.as_ref(),
    );

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    for stroke in &plan {
        let mut cum_dists: Vec<f64> = Vec::with_capacity(stroke.points.len());
        let mut acc = 0.0;
        let mut prev: Option<(f64, f64)> = None;
        for (x, y, _) in &stroke.points {
            if let Some((px, py)) = prev {
                acc += ((x - px).powi(2) + (y - py).powi(2)).sqrt();
            }
            cum_dists.push(acc);
            prev = Some((*x, *y));
        }
        let points: Vec<Value> = stroke
            .points
            .iter()
            .zip(cum_dists.iter())
            .map(|((x, y, p), d)| {
                json!([x.round(), y.round(), p.clamp(0.0, 1.0), d / 400.0 * 1000.0])
            })
            .collect();
        let c = stroke.color;
        let stroke_args = json!({
            "layer_id": layer_id,
            "brush": brush_name,
            "points": points,
            "size": stroke.size,
            "color": [c[0], c[1], c[2], c[3]],
            "scatter_texture": stroke.scatter,
            "hand_tremor": stroke.tremor,
            "color_breath": 0.1,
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
        "planned": plan.len(),
        "strokes": ok_count,
        "failed": fail_count,
        "texture_type": texture,
        "bbox": [bx0, by0, bx1, by1],
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_texture 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }
    Ok(value)
}

#[inline]
fn srgb_u8_to_linear_lut() -> &'static [f32; 256] {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

#[inline]
fn srgb_u8_to_oklab_with_lut(lut: &[f32; 256], r: u8, g: u8, b: u8) -> [f32; 3] {
    let r = lut[r as usize];
    let g = lut[g as usize];
    let b = lut[b as usize];
    let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
    [
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    ]
}

#[cfg(test)]
#[inline]
pub(super) fn srgb_u8_to_oklab(r: u8, g: u8, b: u8) -> [f32; 3] {
    srgb_u8_to_oklab_with_lut(srgb_u8_to_linear_lut(), r, g, b)
}

pub(super) fn oklab_to_srgb_f32(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    let r = 4.0767417 * l3 - 3.3077116 * m3 + 0.23096993 * s3;
    let g = -1.268438 * l3 + 2.6097574 * m3 - 0.3413194 * s3;
    let bl = -0.00419609 * l3 - 0.7034186 * m3 + 1.7076147 * s3;
    #[inline]
    pub(super) fn to_srgb(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }
    [to_srgb(r), to_srgb(g), to_srgb(bl)]
}

pub(super) struct BilinearOklabField {
    /// 网格阶数。
    pub(super) s: usize,
    /// S×S 格点 OKLab（行主序）。
    pub(super) cells: Vec<[f32; 3]>,
    /// S×S 等明度切向角（度）。
    pub(super) grad_angle: Vec<f32>,
    /// S×S 明度梯度模。
    pub(super) grad_mag: Vec<f32>,
    /// 采样区域 `(x0, y0, x1, y1)`。
    pub(super) bbox: (f64, f64, f64, f64),
}

fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

impl BilinearOklabField {
    /// 从 RGBA8 像素构建。透明像素（a<16）不参与平均。
    pub(super) fn build(
        pixels: &[u8],
        w: usize,
        h: usize,
        s: usize,
        bbox: (f64, f64, f64, f64),
    ) -> Self {
        let s = s.clamp(4, 24);
        let mut cells = vec![[0.0f32; 3]; s * s];
        let mut counts = vec![0u32; s * s];
        let w_safe = w.max(1);
        let h_safe = h.max(1);
        let lut = srgb_u8_to_linear_lut();
        let mut x_bounds = [0usize; 25];
        {
            let mut gx = 0usize;
            for ci in 0..s {
                while gx < w_safe && (gx * s / w_safe).min(s - 1) == ci {
                    gx += 1;
                }
                x_bounds[ci + 1] = gx;
            }
        }
        let total_px = pixels.len() / 4;
        let full_rows = total_px / w_safe;
        for gy in 0..full_rows {
            let cj = (gy * s / h_safe).min(s - 1);
            let row_base = gy * w_safe * 4;
            let cell_row = cj * s;
            for ci in 0..s {
                let x0 = x_bounds[ci];
                let x1 = x_bounds[ci + 1];
                if x0 == x1 {
                    continue;
                }
                let c = &mut cells[cell_row + ci];
                let mut sum0 = c[0];
                let mut sum1 = c[1];
                let mut sum2 = c[2];
                let mut cnt = counts[cell_row + ci];
                for px in pixels[row_base + x0 * 4..row_base + x1 * 4].chunks_exact(4) {
                    if px[3] < 16 {
                        continue;
                    }
                    let lab = srgb_u8_to_oklab_with_lut(lut, px[0], px[1], px[2]);
                    sum0 += lab[0];
                    sum1 += lab[1];
                    sum2 += lab[2];
                    cnt += 1;
                }
                c[0] = sum0;
                c[1] = sum1;
                c[2] = sum2;
                counts[cell_row + ci] = cnt;
            }
        }
        for idx in (full_rows * w_safe)..total_px {
            let off = idx * 4;
            let px = &pixels[off..off + 4];
            if px[3] < 16 {
                continue;
            }
            let gx = idx - full_rows * w_safe;
            let ci = (gx * s / w_safe).min(s - 1);
            let cj = (full_rows * s / h_safe).min(s - 1);
            let lab = srgb_u8_to_oklab_with_lut(lut, px[0], px[1], px[2]);
            let c = &mut cells[cj * s + ci];
            c[0] += lab[0];
            c[1] += lab[1];
            c[2] += lab[2];
            counts[cj * s + ci] += 1;
        }
        let mut total = [0f32; 3];
        let mut tn = 0u32;
        for i in 0..s * s {
            if counts[i] > 0 {
                total[0] += cells[i][0];
                total[1] += cells[i][1];
                total[2] += cells[i][2];
                tn += counts[i];
            }
        }
        let gavg = if tn > 0 {
            [
                total[0] / tn as f32,
                total[1] / tn as f32,
                total[2] / tn as f32,
            ]
        } else {
            [0.5, 0.0, 0.0]
        };
        for i in 0..s * s {
            if counts[i] > 0 {
                let n = counts[i] as f32;
                cells[i][0] /= n;
                cells[i][1] /= n;
                cells[i][2] /= n;
            } else {
                cells[i] = gavg;
            }
        }
        let mut grad_angle = vec![0f32; s * s];
        let mut grad_mag = vec![0f32; s * s];
        for j in 0..s {
            for i in 0..s {
                let xm = cells[j * s + i.saturating_sub(1)][0];
                let xp = cells[j * s + (i + 1).min(s - 1)][0];
                let ym = cells[j.saturating_sub(1) * s + i][0];
                let yp = cells[(j + 1).min(s - 1) * s + i][0];
                let dx = (xp - xm) / 2.0;
                let dy = (yp - ym) / 2.0;
                grad_angle[j * s + i] = dx.atan2(-dy).to_degrees();
                grad_mag[j * s + i] = (dx * dx + dy * dy).sqrt();
            }
        }
        Self {
            s,
            cells,
            grad_angle,
            grad_mag,
            bbox,
        }
    }

    /// 网格双线性插值（标量场用）。
    pub(super) fn bilerp_field(&self, field: &[f32], u: f64, v: f64) -> f32 {
        let s = self.s;
        let fx = (u.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let fy = (v.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(s - 1);
        let y1 = (y0 + 1).min(s - 1);
        let tx = (fx - x0 as f64) as f32;
        let ty = (fy - y0 as f64) as f32;
        let a = field[y0 * s + x0];
        let b = field[y0 * s + x1];
        let c = field[y1 * s + x0];
        let d = field[y1 * s + x1];
        a * (1.0 - tx) * (1.0 - ty) + b * tx * (1.0 - ty) + c * (1.0 - tx) * ty + d * tx * ty
    }

    /// 归一化坐标 (u,v)∈[0,1]² 处的 OKLab 双线性采样。
    pub(super) fn sample_lab(&self, u: f64, v: f64) -> [f32; 3] {
        let s = self.s;
        let fx = (u.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let fy = (v.clamp(0.0, 1.0) * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let tx = (fx - x0 as f64) as f32;
        let ty = (fy - y0 as f64) as f32;
        let mut out = [0f32; 3];
        let wx = catmull_rom_weights(tx);
        let wy = catmull_rom_weights(ty);
        for (k, slot) in out.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for (j, wyj) in wy.iter().enumerate() {
                let yy = (y0 as isize + j as isize - 1).clamp(0, s as isize - 1) as usize;
                let mut row = 0.0f32;
                for (i, wxi) in wx.iter().enumerate() {
                    let xx = (x0 as isize + i as isize - 1).clamp(0, s as isize - 1) as usize;
                    row += self.cells[yy * s + xx][k] * wxi;
                }
                acc += row * wyj;
            }
            *slot = acc;
        }
        out
    }

    /// 文档坐标 → 归一化场坐标。
    pub(super) fn to_uv(&self, x: f64, y: f64) -> (f64, f64) {
        let (bx0, by0, bx1, by1) = self.bbox;
        let u = (x - bx0) / (bx1 - bx0).max(1e-9);
        let v = (y - by0) / (by1 - by0).max(1e-9);
        (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
    }

    /// 文档坐标处的采样色（sRGB 0..1）与等明度角（度）、梯度模。
    pub(super) fn sample_at(&self, x: f64, y: f64) -> ([f32; 3], f64, f32) {
        let (u, v) = self.to_uv(x, y);
        let lab = self.sample_lab(u, v);
        let rgb = oklab_to_srgb_f32(lab[0], lab[1], lab[2]);
        let s = self.s;
        let fx = (u * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let fy = (v * (s - 1) as f64).clamp(0.0, (s - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(s - 1);
        let y1 = (y0 + 1).min(s - 1);
        let tx = (fx - x0 as f64) as f32;
        let ty = (fy - y0 as f64) as f32;
        let mut vx = 0f32;
        let mut vy = 0f32;
        for (gx, gy, w) in [
            (x0, y0, (1.0 - tx) * (1.0 - ty)),
            (x1, y0, tx * (1.0 - ty)),
            (x0, y1, (1.0 - tx) * ty),
            (x1, y1, tx * ty),
        ] {
            let rad = self.grad_angle[gy * s + gx].to_radians();
            vx += w * rad.cos();
            vy += w * rad.sin();
        }
        let ang = if vx.abs() < 1e-9 && vy.abs() < 1e-9 {
            0.0
        } else {
            vy.atan2(vx).to_degrees() as f64
        };
        let mag = self.bilerp_field(&self.grad_mag, u, v);
        (rgb, ang, mag)
    }
}

fn crop_rgba_to_region(
    w: u32,
    h: u32,
    px: Vec<u8>,
    region: yanshi_core::Bbox,
) -> (u32, u32, Vec<u8>) {
    let x0 = region.x.floor().max(0.0) as u32;
    let y0 = region.y.floor().max(0.0) as u32;
    let x1 = (region.x + region.w).ceil().max(0.0) as u32;
    let y1 = (region.y + region.h).ceil().max(0.0) as u32;
    let x1 = x1.min(w);
    let y1 = y1.min(h);
    if x1 <= x0 || y1 <= y0 {
        return (0, 0, Vec::new());
    }
    if x0 == 0 && y0 == 0 && x1 == w && y1 == h {
        return (w, h, px);
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for y in y0..y1 {
        let start = ((y * w + x0) * 4) as usize;
        let end = start + (cw * 4) as usize;
        if end <= px.len() {
            out.extend_from_slice(&px[start..end]);
        }
    }
    (cw, ch, out)
}

pub(super) fn read_reference_rgba(
    ctx: &mut ToolContext<'_>,
    ref_src: &str,
    region: yanshi_core::Bbox,
) -> Result<(u32, u32, Vec<u8>)> {
    {
        let state = document_state(ctx)?;
        if state.layers.contains_key(ref_src) {
            return ctx
                .workspace
                .render_region_raw_layer(&ctx.doc_id, region, ref_src);
        }
    }
    if ref_src.starts_with("sha256:") {
        if let Ok(hash) = ref_src.parse::<yanshi_core::BlobHash>() {
            if let Ok(bytes) = ctx.workspace.store().get(&hash) {
                if let Some((w, h, px)) = yanshi_render::png::decode_png(&bytes) {
                    return Ok(crop_rgba_to_region(w, h, px, region));
                }
            }
        }
    }
    let (bytes, _) = crate::file_source::resolve_local_path(
        ref_src,
        ctx.workspace.root_path(),
        crate::file_source::max_upload_bytes(),
    )?;
    yanshi_render::png::decode_png(&bytes)
        .map(|(w, h, px)| crop_rgba_to_region(w, h, px, region))
        .ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, "「ref」文件不是有效 PNG".to_owned())
        })
}

fn pass2_target(area: f64, density: f64, len_mult: f64, size: f64) -> usize {
    let denom = (len_mult * size * size).max(1e-9);
    let cover = area * density.clamp(0.0, 1.0) / denom;
    (cover as usize).clamp(40, 3000)
}

fn trace_iso_walk(
    tangent: impl Fn(f64, f64) -> Option<(f64, f64)>,
    fallback: (f64, f64),
    center: (f64, f64),
    init_dir: (f64, f64),
    half_len: f64,
    steps_per_half: usize,
    bbox: (f64, f64, f64, f64),
) -> Vec<(f64, f64)> {
    let (bx0, by0, bx1, by1) = bbox;
    let walk_half = |start: (f64, f64), dir: (f64, f64)| -> Vec<(f64, f64)> {
        let mut pts = vec![start];
        if steps_per_half == 0 || half_len <= 0.0 {
            return pts;
        }
        let step = half_len / steps_per_half as f64;
        let mut cur = start;
        let mut d = dir;
        for _ in 0..steps_per_half {
            let t = tangent(cur.0, cur.1).unwrap_or(fallback);
            let t = if t.0 * d.0 + t.1 * d.1 < 0.0 {
                (-t.0, -t.1)
            } else {
                t
            };
            d = t;
            let mut nx = cur.0 + d.0 * step;
            let mut ny = cur.1 + d.1 * step;
            let hit = nx < bx0 || nx > bx1 || ny < by0 || ny > by1;
            nx = nx.clamp(bx0, bx1);
            ny = ny.clamp(by0, by1);
            pts.push((nx, ny));
            if hit {
                break;
            }
            cur = (nx, ny);
        }
        pts
    };
    let mut back = walk_half(center, (-init_dir.0, -init_dir.1));
    let fwd = walk_half(center, init_dir);
    back.reverse();
    back.extend_from_slice(&fwd[1..]);
    back
}

fn rotate_dir(dir: (f64, f64), angle: f64) -> (f64, f64) {
    let (s, c) = angle.sin_cos();
    (dir.0 * c - dir.1 * s, dir.0 * s + dir.1 * c)
}

fn polyline_point_at(walk: &[(f64, f64)], u: f64) -> (f64, f64) {
    if walk.len() < 2 {
        return walk.first().copied().unwrap_or((0.0, 0.0));
    }
    let mut total = 0.0;
    let mut cum = vec![0.0];
    for w in walk.windows(2) {
        total += ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
        cum.push(total);
    }
    if total <= 0.0 {
        return walk[0];
    }
    let target = u.clamp(0.0, 1.0) * total;
    for (i, w) in walk.windows(2).enumerate() {
        let (a, b) = (cum[i], cum[i + 1]);
        if target <= b || i + 2 == walk.len() {
            let f = if b > a { (target - a) / (b - a) } else { 0.0 };
            return (
                w[0].0 + (w[1].0 - w[0].0) * f,
                w[0].1 + (w[1].1 - w[0].1) * f,
            );
        }
    }
    walk.last().copied().unwrap_or((0.0, 0.0))
}

pub(super) fn write_smart_sample(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    set_inner_wait_for_render(ctx, args);
    let ref_src = require_str(args, "ref")?;
    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let samples = args
        .get("samples")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(4, 24) as usize;
    let density = args
        .get("density")
        .and_then(Value::as_f64)
        .unwrap_or(0.6)
        .clamp(0.0, 1.0);
    let texture_type = optional_str(args, "texture_type").unwrap_or_else(|| "fabric".to_owned());
    let texture_for_profile = match texture_type.as_str() {
        "canvas" | "fabric" | "skin" | "stone" | "wood" | "fold" => texture_type.clone(),
        "smooth" => "smooth".to_owned(),
        _ => {
            return Err(crate::tools::err_detail!(InvalidArgument, format!("texture_type 必须是 smooth/fabric/fold/canvas/skin/stone/wood，得到 {texture_type}" )))
        }
    };

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_sample 缺少必填参数 shape".to_owned()
        )
    })?;
    let parsed = parse_smart_shape(shape, "smart_sample")?;
    let (bx0, by0, bx1, by1) = parsed.bbox;
    let sw = (bx1 - bx0).max(1.0);
    let sh = (by1 - by0).max(1.0);

    let (rx0, ry0, rx1, ry1) = match args.get("ref_bbox").and_then(Value::as_array) {
        Some(arr) if arr.len() >= 4 => {
            let x = arr[0].as_f64().unwrap_or(bx0);
            let y = arr[1].as_f64().unwrap_or(by0);
            let w = arr[2].as_f64().unwrap_or(sw).max(1.0);
            let h = arr[3].as_f64().unwrap_or(sh).max(1.0);
            (x, y, x + w, y + h)
        }
        _ => (bx0, by0, bx1, by1),
    };
    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f64, d.state().height as f64))
        .unwrap_or((4096.0, 4096.0));
    let crx0 = rx0.clamp(0.0, doc_w);
    let cry0 = ry0.clamp(0.0, doc_h);
    let crx1 = rx1.clamp(0.0, doc_w).max(crx0 + 1.0);
    let cry1 = ry1.clamp(0.0, doc_h).max(cry0 + 1.0);

    let region = yanshi_core::Bbox::new(crx0, cry0, crx1, cry1);
    let (rw, rh, rpixels) = read_reference_rgba(ctx, &ref_src, region)?;
    if rw == 0 || rh == 0 || rpixels.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "参考源无像素".to_owned()
        ));
    }
    let field = BilinearOklabField::build(
        &rpixels,
        rw as usize,
        rh as usize,
        samples,
        (crx0, cry0, crx1, cry1),
    );
    let srgb_f32_l = |r: f32, g: f32, b: f32| -> f32 {
        let to_linear = |c: f32| -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let r = to_linear(r);
        let g = to_linear(g);
        let b = to_linear(b);
        let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
        let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
        let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s
    };
    let sample_ref = |x: f64, y: f64| -> ([f32; 3], f64, f32) {
        let u = ((x - bx0) / sw).clamp(0.0, 1.0);
        let v = ((y - by0) / sh).clamp(0.0, 1.0);
        let fx = crx0 + u * (crx1 - crx0);
        let fy = cry0 + v * (cry1 - cry0);
        field.sample_at(fx, fy)
    };

    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or((sw.min(sh) / 20.0).clamp(4.0, 30.0))
        .clamp(1.0, 60.0);
    let profile = if texture_for_profile == "smooth" {
        TextureProfile {
            len_mult: 6.0,
            jitter: 0.15,
            cluster: 0.0,
            scatter: 0.25,
            tremor: 0.01,
            base_alpha: 0.30,
            pair_offset_mult: 0.0,
            dark_l_shift: 0.0,
            light_l_shift: 0.0,
        }
    } else {
        get_texture_profile(&texture_for_profile)
    };
    let seed = ((bx0 * 73856093.0 + by0 * 19349663.0 + bx1 * 83492791.0) as u64)
        .wrapping_add(0x9E3779B97F4A7C15);
    let mut rng = TextureXorShift(seed.max(1));
    let clip_sel = optional_str(args, "clip_to_selection").unwrap_or_default();

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    let emit = |ctx: &mut ToolContext<'_>,
                pts: &[(f64, f64, f64)],
                size: f64,
                color: [f32; 4],
                hardness: f64,
                ok_count: &mut usize,
                fail_count: &mut usize,
                first_error: &mut Option<String>| {
        let mut acc = 0.0;
        let mut prev: Option<(f64, f64)> = None;
        let points: Vec<Value> = pts
            .iter()
            .map(|(x, y, p)| {
                if let Some((px, py)) = prev {
                    acc += ((x - px).powi(2) + (y - py).powi(2)).sqrt();
                }
                prev = Some((*x, *y));
                json!([
                    x.round(),
                    y.round(),
                    p.clamp(0.0, 1.0),
                    acc / 400.0 * 1000.0
                ])
            })
            .collect();
        if points.len() < 2 {
            return;
        }
        let stroke_args = json!({
            "layer_id": layer_id,
            "brush": brush_name,
            "points": points,
            "size": size,
            "color": [color[0], color[1], color[2], color[3]],
            "color_space": "srgb",
            "hardness": hardness,
            "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
            "preview": false,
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

    let long_axis_horizontal = sw >= sh;
    let iso_tangent = |cx: f64, cy: f64| -> Option<(f64, f64)> {
        let e = 1.0;
        let l = |c: [f32; 3]| srgb_f32_l(c[0], c[1], c[2]);
        let (ca, _, _) = sample_ref(cx - e, cy);
        let (cb, _, _) = sample_ref(cx + e, cy);
        let (cc, _, _) = sample_ref(cx, cy - e);
        let (cd, _, _) = sample_ref(cx, cy + e);
        let span = 2.0 * e; // f64
        let gx = f64::from(l(cb) - l(ca)) / span;
        let gy = f64::from(l(cd) - l(cc)) / span;
        let mag = (gx * gx + gy * gy).sqrt();
        if mag < 0.005 {
            return None;
        }
        Some((-gy / mag, gx / mag))
    };
    let size_base = sw.min(sh) / (samples as f64 * 0.65);
    let n1 = (2 * samples).clamp(8, 48);
    for i in 0..n1 {
        let t = (i as f64 + 0.5) / n1 as f64;
        let jitter = rng.gaussian() * 0.02;
        let tc = (t + jitter).clamp(0.0, 1.0);
        let (lx0, ly0, lx1, ly1) = if long_axis_horizontal {
            (bx0, by0 + tc * sh, bx1, by0 + tc * sh)
        } else {
            (bx0 + tc * sw, by0, bx0 + tc * sw, by1)
        };
        let (cx0, cy0) = ((lx0 + lx1) / 2.0, (ly0 + ly1) / 2.0);
        let long_dir = if long_axis_horizontal {
            (1.0, 0.0)
        } else {
            (0.0, 1.0)
        };
        let golden = 2.399_963_229_728_653_5; // 137.508°
        let flat_dir = rotate_dir(long_dir, i as f64 * golden);
        let init_dir = iso_tangent(cx0, cy0).unwrap_or(flat_dir);
        let walk = trace_iso_walk(
            iso_tangent,
            flat_dir,
            (cx0, cy0),
            init_dir,
            0.4 * sw.max(sh),
            8,
            (bx0, by0, bx1, by1),
        );
        let walk = if walk.len() < 2 {
            vec![(lx0, ly0), (lx1, ly1)]
        } else {
            walk
        };
        let (x0s, y0s) = walk[0];
        let (x1s, y1s) = walk.last().copied().unwrap_or((lx1, ly1));
        let (c0, _, _) = sample_ref(x0s, y0s);
        let (c1, _, _) = sample_ref(x1s, y1s);
        let dl = (srgb_f32_l(c1[0], c1[1], c1[2]) - srgb_f32_l(c0[0], c0[1], c0[2])).abs();
        let nseg = if dl > 0.12 {
            3
        } else if dl > 0.06 {
            2
        } else {
            1
        };
        for s in 0..nseg {
            let u0 = s as f64 / nseg as f64;
            let u1 = (s + 1) as f64 / nseg as f64;
            let um = (u0 + u1) / 2.0;
            let (mx, my) = polyline_point_at(&walk, um);
            if !parsed.contains(mx, my) {
                continue;
            }
            let (rgb, _, _) = sample_ref(mx, my);
            let npts = 8usize;
            let mut pts = Vec::with_capacity(npts);
            for k in 0..npts {
                let u = u0 + (u1 - u0) * k as f64 / (npts - 1) as f64;
                let (px, py) = polyline_point_at(&walk, u);
                let uu = k as f64 / (npts - 1) as f64;
                let p = 0.25 + 0.55 * (std::f64::consts::PI * uu).sin();
                pts.push((px, py, p));
            }
            emit(
                ctx,
                &pts,
                size_base,
                [rgb[0], rgb[1], rgb[2], 0.55],
                0.25, // softness 0.75 → hardness 0.25
                &mut ok_count,
                &mut fail_count,
                &mut first_error,
            );
        }
    }

    let max_mag = field.grad_mag.iter().fold(0f32, |a, &b| a.max(b)).max(1e-6);
    let target2 = pass2_target(sw * sh, density, profile.len_mult, size);
    let mut made2 = 0usize;
    let mut tries = 0usize;
    let grid_n = ((target2 as f64 * 2.5).sqrt().ceil() as usize).max(8);
    let mut candidates = Vec::new();
    for gy in 0..grid_n {
        for gx in 0..grid_n {
            let jx = rng.gaussian() * 0.3;
            let jy = rng.gaussian() * 0.3;
            let x = bx0 + ((gx as f64 + 0.5 + jx) / grid_n as f64) * sw;
            let y = by0 + ((gy as f64 + 0.5 + jy) / grid_n as f64) * sh;
            if parsed.contains(x, y) {
                candidates.push((x, y));
            }
        }
    }
    for i in (1..candidates.len()).rev() {
        let j = (rng.next_f64() * (i + 1) as f64) as usize;
        candidates.swap(i, j);
    }
    for (sx, sy) in candidates {
        if made2 >= target2 || tries > target2 * 4 {
            break;
        }
        tries += 1;
        let (rgb, ang_deg, mag) = sample_ref(sx, sy);
        let accept = 0.15 + 0.85 * (mag / max_mag).clamp(0.0, 1.0);
        if rng.next_f64() > accept as f64 {
            continue;
        }
        let ang = ang_deg.to_radians();
        let len = size * profile.len_mult * rng.range(0.75, 1.25);
        let npts = 6usize;
        let mut pts = Vec::with_capacity(npts);
        for k in 0..npts {
            let u = k as f64 / (npts - 1) as f64;
            let t = u - 0.5;
            let nx = -ang.sin();
            let ny = ang.cos();
            let wob = rng.gaussian() * len * 0.03;
            let px = sx + t * len * ang.cos() + wob * nx;
            let py = sy + t * len * ang.sin() + wob * ny;
            let p = 0.3 + 0.5 * (std::f64::consts::PI * u).sin();
            pts.push((px, py, p));
        }
        let alpha = rng.range(0.18, profile.base_alpha.max(0.18)).min(1.0) as f32;
        emit(
            ctx,
            &pts,
            size,
            [rgb[0], rgb[1], rgb[2], alpha],
            0.6,
            &mut ok_count,
            &mut fail_count,
            &mut first_error,
        );
        made2 += 1;
    }

    let total = ok_count + fail_count;
    let mut value = json!({
        "ok": fail_count == 0 && ok_count > 0,
        "strokes": ok_count,
        "failed": fail_count,
        "planned": total,
        "texture_type": texture_for_profile,
        "samples": samples,
        "bbox": [bx0, by0, bx1, by1],
        "ref": ref_src,
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_sample 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }
    Ok(value)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn erase_shape_runs(
    parsed: &ParsedSmartShape,
    invert: bool,
    rx0: f64,
    ry0: f64,
    rx1: f64,
    ry1: f64,
    row_step: f64,
    col_step: f64,
) -> Vec<Vec<(f64, f64)>> {
    let want_erase = |x: f64, y: f64| -> bool {
        let inside = parsed.contains(x, y);
        if invert {
            !inside
        } else {
            inside
        }
    };
    let mut rows = Vec::new();
    let mut y = ry0;
    while y <= ry1 {
        let mut runs: Vec<(f64, f64)> = Vec::new();
        let mut x = rx0;
        let mut run_start: Option<f64> = None;
        while x <= rx1 {
            if want_erase(x, y) {
                if run_start.is_none() {
                    run_start = Some(x);
                }
            } else if let Some(s) = run_start.take() {
                runs.push((s, x - col_step));
            }
            x += col_step;
        }
        if let Some(s) = run_start.take() {
            runs.push((s, rx1));
        }
        rows.push(runs);
        y += row_step;
    }
    rows
}

pub(super) fn write_smart_erase_shape(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    let invert = args.get("invert").and_then(Value::as_bool).unwrap_or(false);
    let feather = args
        .get("feather")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 256.0);
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(24.0)
        .clamp(4.0, 128.0);

    let shape = args.get("shape").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_erase_shape 缺少必填参数 shape".to_owned()
        )
    })?;
    let parsed = parse_smart_shape(shape, "smart_erase_shape")?;
    let (bx0, by0, bx1, by1) = parsed.bbox;

    let (dw, dh) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f64, d.state().height as f64))
        .unwrap_or((4096.0, 4096.0));
    let (rx0, ry0, rx1, ry1) = if invert {
        (0.0, 0.0, dw, dh)
    } else {
        (
            (bx0 - feather).max(0.0),
            (by0 - feather).max(0.0),
            (bx1 + feather).min(dw),
            (by1 + feather).min(dh),
        )
    };
    if rx1 <= rx0 || ry1 <= ry0 {
        return Ok(json!({
            "ok": true,
            "clipped_out": true,
            "note": "擦除区域与画布无交集 ⇒ 没有可擦除的像素（未提交原子）",
        }));
    }

    let row_step = (size * 0.5).max(2.0);
    let col_step = 2.0;
    let runs_per_row = erase_shape_runs(&parsed, invert, rx0, ry0, rx1, ry1, row_step, col_step);
    let mut path: Vec<(f64, f64)> = Vec::new();
    let mut left_to_right = true;
    let mut y = ry0;
    for runs in &runs_per_row {
        if !runs.is_empty() {
            if left_to_right {
                for (s, e) in runs {
                    path.push((*s, y));
                    path.push((*e, y));
                }
            } else {
                for (s, e) in runs.iter().rev() {
                    path.push((*e, y));
                    path.push((*s, y));
                }
            }
            left_to_right = !left_to_right;
        }
        y += row_step;
    }
    if path.len() < 2 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            "smart_erase_shape：形状内没有可擦除的游程".to_owned()
        ));
    }
    let hardness = (1.0 - (feather / size).clamp(0.0, 1.0) * 0.9).clamp(0.0, 1.0);
    let points: Vec<Value> = path.iter().map(|(x, y)| json!([x, y])).collect();
    let object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": {
            "points": points,
            "size": size,
            "hardness": hardness,
            "opacity": opacity,
        },
    });
    let result = ctx.commit(AtomKind::Erase, payload)?;
    let region = region_of(&result);
    let mut value = finish_mutation(ctx, &result, region)?;
    value["erased_runs"] = json!(path.len() / 2);
    value["invert"] = json!(invert);
    Ok(value)
}

pub(super) struct GuideTable {
    /// 弧长表：(s, x, y, tangent_rad, curvature)。
    pub(super) rows: Vec<(f64, f64, f64, f64, f64)>,
    /// 总弧长。
    pub(super) total: f64,
}

impl GuideTable {
    /// 从折线点列构建。点数 ≥3 时用向心 Catmull-Rom 加密，再按 2px 步长
    pub(super) fn build(pts: &[(f64, f64)]) -> Option<Self> {
        if pts.len() < 2 {
            return None;
        }
        let mut dense: Vec<(f64, f64)> = Vec::new();
        if pts.len() == 2 {
            dense.push(pts[0]);
            dense.push(pts[1]);
        } else {
            for i in 0..pts.len() - 1 {
                let p0 = pts[i.saturating_sub(1)];
                let p1 = pts[i];
                let p2 = pts[i + 1];
                let p3 = pts[(i + 2).min(pts.len() - 1)];
                fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
                    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
                }
                let t0 = 0.0;
                let t1 = t0 + dist(p0, p1).sqrt();
                let t2 = t1 + dist(p1, p2).sqrt();
                let t3 = t2 + dist(p2, p3).sqrt();
                let n = 16usize;
                for k in 0..=n {
                    if i > 0 && k == 0 {
                        continue; // 避免段间重复点
                    }
                    let t = t1 + (t2 - t1) * k as f64 / n as f64;
                    let a1x = (t1 - t) / (t1 - t0).max(1e-9) * p0.0
                        + (t - t0) / (t1 - t0).max(1e-9) * p1.0;
                    let a1y = (t1 - t) / (t1 - t0).max(1e-9) * p0.1
                        + (t - t0) / (t1 - t0).max(1e-9) * p1.1;
                    let a2x = (t2 - t) / (t2 - t1).max(1e-9) * p1.0
                        + (t - t1) / (t2 - t1).max(1e-9) * p2.0;
                    let a2y = (t2 - t) / (t2 - t1).max(1e-9) * p1.1
                        + (t - t1) / (t2 - t1).max(1e-9) * p2.1;
                    let a3x = (t3 - t) / (t3 - t2).max(1e-9) * p2.0
                        + (t - t2) / (t3 - t2).max(1e-9) * p3.0;
                    let a3y = (t3 - t) / (t3 - t2).max(1e-9) * p2.1
                        + (t - t2) / (t3 - t2).max(1e-9) * p3.1;
                    let b1x =
                        (t2 - t) / (t2 - t0).max(1e-9) * a1x + (t - t0) / (t2 - t0).max(1e-9) * a2x;
                    let b1y =
                        (t2 - t) / (t2 - t0).max(1e-9) * a1y + (t - t0) / (t2 - t0).max(1e-9) * a2y;
                    let b2x =
                        (t3 - t) / (t3 - t1).max(1e-9) * a2x + (t - t1) / (t3 - t1).max(1e-9) * a3x;
                    let b2y =
                        (t3 - t) / (t3 - t1).max(1e-9) * a2y + (t - t1) / (t3 - t1).max(1e-9) * a3y;
                    let cx =
                        (t2 - t) / (t2 - t1).max(1e-9) * b1x + (t - t1) / (t2 - t1).max(1e-9) * b2x;
                    let cy =
                        (t2 - t) / (t2 - t1).max(1e-9) * b1y + (t - t1) / (t2 - t1).max(1e-9) * b2y;
                    dense.push((cx, cy));
                }
            }
        }
        if dense.len() < 2 {
            return None;
        }
        let mut cum = vec![0.0];
        for i in 1..dense.len() {
            let d = ((dense[i].0 - dense[i - 1].0).powi(2) + (dense[i].1 - dense[i - 1].1).powi(2))
                .sqrt();
            cum.push(cum[i - 1] + d);
        }
        let total = *cum.last().unwrap_or(&0.0);
        if total < 1.0 {
            return None;
        }
        const MAX_GUIDE_POINTS: usize = 10_000;
        const MAX_GUIDE_ARC: f64 = 400_000.0; // 400k px 弧长
        const MAX_GUIDE_ROWS: usize = 200_001; // 400k / 2px + 1
        if pts.len() > MAX_GUIDE_POINTS {
            return None;
        }
        if total > MAX_GUIDE_ARC {
            return None;
        }
        let step = 2.0;
        let n = (total / step).ceil() as usize + 1;
        if n > MAX_GUIDE_ROWS {
            return None;
        }
        let mut rows = Vec::with_capacity(n);
        let mut di = 0usize;
        for k in 0..n {
            let s = (k as f64 * step).min(total);
            while di + 1 < dense.len() && cum[di + 1] < s {
                di += 1;
            }
            let i2 = (di + 1).min(dense.len() - 1);
            let seg = (cum[i2] - cum[di]).max(1e-9);
            let t = ((s - cum[di]) / seg).clamp(0.0, 1.0);
            let x = dense[di].0 + (dense[i2].0 - dense[di].0) * t;
            let y = dense[di].1 + (dense[i2].1 - dense[di].1) * t;
            let ip = di.saturating_sub(1);
            let in_ = (di + 2).min(dense.len() - 1);
            let tx = dense[in_].0 - dense[ip].0;
            let ty = dense[in_].1 - dense[ip].1;
            let tangent = ty.atan2(tx);
            rows.push((s, x, y, tangent, 0.0));
        }
        let m = rows.len();
        let mut with_k = Vec::with_capacity(m);
        for i in 0..m {
            let ip = rows[i.saturating_sub(1)];
            let in_ = rows[(i + 1).min(m - 1)];
            let ds = (in_.0 - ip.0).max(1e-9);
            let t0x = ip.3.cos();
            let t0y = ip.3.sin();
            let t1x = in_.3.cos();
            let t1y = in_.3.sin();
            let ax = (t1x - t0x) / ds;
            let ay = (t1y - t0y) / ds;
            let kappa = (t0x * ay - t0y * ax).abs();
            let (s, x, y, tangent, _) = rows[i];
            with_k.push((s, x, y, tangent, kappa));
        }
        Some(Self {
            rows: with_k,
            total,
        })
    }

    /// 弧长 s 处的 (x, y, tangent, curvature)（线性插值）。
    pub(super) fn at(&self, s: f64) -> (f64, f64, f64, f64) {
        let s = s.clamp(0.0, self.total);
        let n = self.rows.len();
        if n == 0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let mut lo = 0usize;
        let mut hi = n - 1;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.rows[mid].0 < s {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let i1 = lo.min(n - 1);
        let i0 = i1.saturating_sub(1);
        let (s0, x0, y0, t0, k0) = self.rows[i0];
        let (s1, x1, y1, t1, k1) = self.rows[i1];
        let tt = if (s1 - s0).abs() < 1e-9 {
            0.0
        } else {
            (s - s0) / (s1 - s0)
        };
        (
            x0 + (x1 - x0) * tt,
            y0 + (y1 - y0) * tt,
            t0 + (t1 - t0) * tt,
            k0 + (k1 - k0) * tt,
        )
    }
}

pub(super) fn write_smart_hatch_follow(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    require_smart_layer_alive(ctx, &layer_id)?;
    set_inner_wait_for_render(ctx, args);
    let brush_name = optional_str(args, "brush").unwrap_or_else(|| "calligraphy".to_owned());
    let color = args.get("color").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "smart_hatch_follow 缺少必填参数 color".to_owned()
        )
    })?;
    let color_arr: [f32; 4] = match color {
        Value::Array(arr) => [
            arr.first().and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32,
            arr.get(3).and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ],
        _ => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "color 应为 [r,g,b,a] 数组".to_owned()
            ))
        }
    };
    let width = args
        .get("width")
        .and_then(Value::as_f64)
        .unwrap_or(40.0)
        .clamp(4.0, 500.0);
    let density = args
        .get("density")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(5.0)
        .clamp(1.0, 40.0);

    let guides_v = args
        .get("guides")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                "smart_hatch_follow 缺少必填参数 guides".to_owned()
            )
        })?;
    let mut tables = Vec::new();
    for g in guides_v {
        let pts: Vec<(f64, f64)> = g
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        p.as_array().and_then(|pair| {
                            if pair.len() >= 2 {
                                Some((
                                    pair[0].as_f64().unwrap_or(0.0),
                                    pair[1].as_f64().unwrap_or(0.0),
                                ))
                            } else {
                                None
                            }
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(t) = GuideTable::build(&pts) {
            tables.push(t);
        }
    }
    if tables.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "guides 中没有可用的引导线（每条至少 2 个点）".to_owned()
        ));
    }

    let clip_shape: Option<ParsedSmartShape> = args
        .get("shape")
        .map(|s| parse_smart_shape(s, "smart_hatch_follow"))
        .transpose()?;
    let inside_clip =
        |x: f64, y: f64| -> bool { clip_shape.as_ref().is_none_or(|p| p.contains(x, y)) };

    let seed = {
        let mut h = 0u64;
        for t in &tables {
            h = h.wrapping_add((t.total * 1000.0) as u64);
        }
        h.wrapping_add(0x9E3779B97F4A7C15).max(1)
    };
    let mut rng = TextureXorShift(seed);
    let clip_sel = optional_str(args, "clip_to_selection").unwrap_or_default();

    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut first_error: Option<String> = None;
    let l_base = size * 6.0;

    for table in &tables {
        let rows_n = ((width / (size * 0.7)).round() as usize).clamp(1, 40);
        for r in 0..rows_n {
            let n_off = if rows_n == 1 {
                0.0
            } else {
                -width / 2.0 + r as f64 * width / (rows_n - 1) as f64
            };
            let delta_s = l_base * 0.7;
            let s_offset = ((r as f64 * 0.6180339887) % 1.0) * delta_s;
            let mut s = s_offset;
            let mut delta_theta = 0.0;
            while s < table.total {
                if rng.next_f64() > density {
                    s += delta_s;
                    continue;
                }
                let (gx, gy, tangent, kappa) = table.at(s);
                let nx = -tangent.sin();
                let ny = tangent.cos();
                let sx = gx + n_off * nx;
                let sy = gy + n_off * ny;
                if !inside_clip(sx, sy) {
                    s += delta_s;
                    continue;
                }
                let len = l_base / (1.0 + 12.0 * kappa) * rng.range(0.70, 1.35);
                let step = (size * 0.4).max(2.0);
                let npts = ((len / step).ceil() as usize).clamp(3, 60);
                let mut pts = Vec::with_capacity(npts);
                let (mut px, mut py) = (sx, sy);
                let mut cs = s; // 当前弧长（用于查曲率/切向）
                let mut ok = true;
                for k in 0..npts {
                    if !inside_clip(px, py) {
                        if pts.len() >= 2 {
                            break;
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    let u = k as f64 / (npts - 1).max(1) as f64;
                    let p = 0.15 + 0.70 * (std::f64::consts::PI * u).sin().powf(0.8);
                    pts.push((px, py, p));
                    let (_, _, tan2, _) = table.at(cs);
                    delta_theta = 0.75 * delta_theta + 0.025 * rng.gaussian();
                    let dir = tan2 + delta_theta;
                    px += dir.cos() * step;
                    py += dir.sin() * step;
                    cs += step;
                }
                if ok && pts.len() >= 2 {
                    let mut acc = 0.0;
                    let mut prev: Option<(f64, f64)> = None;
                    let points: Vec<Value> = pts
                        .iter()
                        .map(|(x, y, p)| {
                            if let Some((ox, oy)) = prev {
                                acc += ((x - ox).powi(2) + (y - oy).powi(2)).sqrt();
                            }
                            prev = Some((*x, *y));
                            json!([
                                x.round(),
                                y.round(),
                                p.clamp(0.0, 1.0),
                                acc / 400.0 * 1000.0
                            ])
                        })
                        .collect();
                    let stroke_args = json!({
                        "layer_id": layer_id,
                        "brush": brush_name,
                        "points": points,
                        "size": size,
                        "color": [color_arr[0], color_arr[1], color_arr[2], color_arr[3]],
                        "clip_to_selection": if clip_sel.is_empty() { Value::Null } else { json!(clip_sel) },
                        "preview": false,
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
                s += delta_s;
            }
        }
    }

    let mut value = json!({
        "ok": fail_count == 0 && ok_count > 0,
        "strokes": ok_count,
        "failed": fail_count,
        "guides": tables.len(),
    });
    if let Some(err) = first_error.as_ref() {
        value["first_error"] = json!(err);
    }
    if ok_count == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!(
                "smart_hatch_follow 所有 {fail_count} 笔都失败：{}",
                first_error.unwrap_or_default()
            )
        ));
    }
    Ok(value)
}

pub(super) fn sample_layer_average(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    bx0: f64,
    by0: f64,
    bx1: f64,
    by1: f64,
) -> Result<[f64; 3]> {
    use yanshi_core::Bbox;
    let region = Bbox::new(bx0, by0, bx1, by1);
    let (w, h, pixels) = ctx
        .workspace
        .render_region_raw_layer(&ctx.doc_id, region, layer_id)?;
    if w == 0 || h == 0 || pixels.is_empty() {
        return Ok([0.5, 0.5, 0.5]);
    }
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut count = 0u64;
    for px in pixels.chunks_exact(4) {
        if px[3] > 16 {
            r_sum += u64::from(px[0]);
            g_sum += u64::from(px[1]);
            b_sum += u64::from(px[2]);
            count += 1;
        }
    }
    if count == 0 {
        return Ok([0.5, 0.5, 0.5]);
    }
    Ok([
        r_sum as f64 / count as f64 / 255.0,
        g_sum as f64 / count as f64 / 255.0,
        b_sum as f64 / count as f64 / 255.0,
    ])
}

pub(super) fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, l)
}

pub(super) fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s.abs() < f64::EPSILON {
        return (l, l, l);
    }
    let hue_to_rgb = |p: f64, q: f64, mut t: f64| -> f64 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 1.0 / 2.0 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    (
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    )
}

pub(super) fn derive_stroke_color(
    rng: &mut TextureXorShift,
    base_rgb: [f64; 3],
    texture: &str,
    is_highlight: bool,
    is_macro: bool,
    base_alpha: f64,
) -> [f64; 4] {
    let (h, s, l) = rgb_to_hsl(base_rgb[0], base_rgb[1], base_rgb[2]);
    let (r, g, b) = if is_highlight {
        let l2 = (l * rng.range(1.08, 1.12)).clamp(0.0, 1.0);
        hsl_to_rgb(h, s, l2)
    } else {
        let l2 = (l * rng.range(0.82, 0.88)).clamp(0.0, 1.0);
        let s2 = if texture == "stone" { s * 0.85 } else { s };
        let (mut r, g, mut b) = hsl_to_rgb(h, s2, l2);
        if texture == "skin" {
            r = (r + 0.03).clamp(0.0, 1.0);
            b = (b - 0.02).clamp(0.0, 1.0);
        }
        (r, g, b)
    };
    let alpha = if is_macro {
        base_alpha * 0.45
    } else {
        let mut a = rng.range(0.18, base_alpha.max(0.18)).min(1.0);
        if is_highlight {
            a *= 0.5;
        }
        a
    };
    [
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        alpha,
    ]
}
#[inline]
fn rgba_to_oklaba_with_lut(lut: &[f32; 256], r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    if a == 0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let alpha = a as f32 * (1.0 / 255.0);
    let lab = srgb_u8_to_oklab_with_lut(lut, r, g, b);
    [
        alpha * lab[0],
        alpha * 2.0 * lab[1],
        alpha * 2.0 * lab[2],
        alpha,
    ]
}

#[cfg(test)]
#[inline]
pub(super) fn rgba_to_oklaba(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    rgba_to_oklaba_with_lut(srgb_u8_to_linear_lut(), r, g, b, a)
}

#[inline]
pub(super) fn oklaba_dist_sq(c1: [f32; 4], c2: [f32; 4]) -> f32 {
    let d0 = c1[0] - c2[0];
    let d1 = c1[1] - c2[1];
    let d2 = c1[2] - c2[2];
    let d3 = c1[3] - c2[3];
    d0 * d0 + d1 * d1 + d2 * d2 + d3 * d3
}

#[inline]
pub(super) fn coverage_u8_from_dist(dist: f32, de_in: f32, de_out: f32) -> u8 {
    if dist <= de_in {
        255
    } else if dist >= de_out {
        0
    } else {
        let t = (de_out - dist) / (de_out - de_in).max(1e-5);
        (t * 255.0 + 0.5) as u8
    }
}

pub(super) const WAND_CHAIN_STEP_RATIO: f32 = 0.5;

pub(super) fn wand_thresholds(tolerance: f64) -> (f32, f32, f32, f32) {
    let t = tolerance.clamp(0.0, 1.0) as f32;
    let de_max = 0.005 + 0.35 * t + 0.85 * t * t;
    let sigma_aa = (0.20 * de_max).max(0.025);
    let de_in = (de_max - sigma_aa).max(0.0);
    let de_out = de_max + sigma_aa;
    (de_max, de_in, de_out, de_max * de_max)
}

pub(super) fn magic_wand_scanline(
    raw: &[u8],
    w: usize,
    h: usize,
    seed_x: usize,
    seed_y: usize,
    tolerance: f64,
    contiguous: bool,
) -> (Vec<u8>, [i32; 4]) {
    let lut = srgb_u8_to_linear_lut();
    let (de_max, de_in, de_out, de_max_sq) = wand_thresholds(tolerance);
    let de_out_sq = de_out * de_out;
    let de_in_sq_safe = if de_in > 0.0 {
        f32::from_bits((de_in * de_in).to_bits().saturating_sub(1))
    } else {
        0.0
    };
    let de_step = WAND_CHAIN_STEP_RATIO * de_max;
    let de_step_sq = de_step * de_step;

    let seed_off = (seed_y * w + seed_x) * 4;
    let c_seed = rgba_to_oklaba_with_lut(
        lut,
        raw[seed_off],
        raw[seed_off + 1],
        raw[seed_off + 2],
        raw[seed_off + 3],
    );

    let mut mask = vec![0u8; w * h];
    let (mut min_x, mut min_y) = (w as i32, h as i32);
    let (mut max_x, mut max_y) = (-1i32, -1i32);
    macro_rules! put {
        ($x:expr, $y:expr, $cov:expr) => {{
            let _i = ($y) * w + ($x);
            if $cov > mask[_i] {
                mask[_i] = $cov;
            }
            let _x = ($x) as i32;
            let _y = ($y) as i32;
            if _x < min_x {
                min_x = _x;
            }
            if _x > max_x {
                max_x = _x;
            }
            if _y < min_y {
                min_y = _y;
            }
            if _y > max_y {
                max_y = _y;
            }
        }};
    }

    let cov_from_sq = |d_sq: f32| -> u8 {
        if d_sq <= de_in_sq_safe {
            255
        } else {
            coverage_u8_from_dist(d_sq.sqrt(), de_in, de_out)
        }
    };

    if !contiguous {
        let mut last_rgba = [0u8; 4];
        let mut last_cov = 0u8;
        let mut has_last = false;
        for y in 0..h {
            let row_px = y * w;
            let mut p = row_px * 4;
            for x in 0..w {
                let rgba = [raw[p], raw[p + 1], raw[p + 2], raw[p + 3]];
                p += 4;
                let cov = if has_last && rgba == last_rgba {
                    last_cov
                } else {
                    let c = rgba_to_oklaba_with_lut(lut, rgba[0], rgba[1], rgba[2], rgba[3]);
                    let d_sq = oklaba_dist_sq(c, c_seed);
                    let v = if d_sq <= de_max_sq && d_sq <= de_step_sq {
                        cov_from_sq(d_sq).max(1)
                    } else if d_sq < de_out_sq {
                        cov_from_sq(d_sq)
                    } else {
                        0
                    };
                    last_rgba = rgba;
                    last_cov = v;
                    has_last = true;
                    v
                };
                if cov > 0 {
                    mask[row_px + x] = cov;
                    let ix = x as i32;
                    let iy = y as i32;
                    if ix < min_x {
                        min_x = ix;
                    }
                    if ix > max_x {
                        max_x = ix;
                    }
                    if iy < min_y {
                        min_y = iy;
                    }
                    if iy > max_y {
                        max_y = iy;
                    }
                }
            }
        }
    } else {
        let lab_at = |x: usize, y: usize| -> [f32; 4] {
            let p = (y * w + x) * 4;
            rgba_to_oklaba_with_lut(lut, raw[p], raw[p + 1], raw[p + 2], raw[p + 3])
        };

        let eval_px = |x: usize, y: usize, c_ref: [f32; 4]| -> (bool, u8, [f32; 4]) {
            let p = (y * w + x) * 4;
            let c = rgba_to_oklaba_with_lut(lut, raw[p], raw[p + 1], raw[p + 2], raw[p + 3]);
            let d_sq = oklaba_dist_sq(c, c_seed);
            if d_sq <= de_max_sq && oklaba_dist_sq(c, c_ref) <= de_step_sq {
                (true, cov_from_sq(d_sq).max(1), c)
            } else if d_sq < de_out_sq {
                (false, cov_from_sq(d_sq), c)
            } else {
                (false, 0, c)
            }
        };

        let mut visited = vec![0u8; w * h];
        let mut row_labs = vec![[0f32; 4]; w];
        let mut stack: Vec<(usize, usize)> = Vec::with_capacity(256);
        visited[seed_y * w + seed_x] = 1;
        stack.push((seed_y, seed_x));
        put!(seed_x, seed_y, 255);

        while let Some((y, sx)) = stack.pop() {
            let c_sx = lab_at(sx, y);
            row_labs[sx] = c_sx;
            let row_off = y * w;

            let mut xl = sx;
            let mut c_parent = c_sx;
            while xl > 0 {
                let nx = xl - 1;
                let idx = row_off + nx;
                if visited[idx] != 0 {
                    break;
                }
                let (is_core, cov, c) = eval_px(nx, y, c_parent);
                if cov > 0 {
                    put!(nx, y, cov);
                }
                if is_core {
                    visited[idx] = 1;
                    row_labs[nx] = c;
                    c_parent = c;
                    xl = nx;
                } else {
                    visited[idx] = 2;
                    break;
                }
            }
            let mut xr = sx;
            c_parent = c_sx;
            while xr + 1 < w {
                let nx = xr + 1;
                let idx = row_off + nx;
                if visited[idx] != 0 {
                    break;
                }
                let (is_core, cov, c) = eval_px(nx, y, c_parent);
                if cov > 0 {
                    put!(nx, y, cov);
                }
                if is_core {
                    visited[idx] = 1;
                    row_labs[nx] = c;
                    c_parent = c;
                    xr = nx;
                } else {
                    visited[idx] = 2;
                    break;
                }
            }
            for ny in [y.wrapping_sub(1), y + 1] {
                if ny >= h {
                    continue;
                }
                let nrow_off = ny * w;
                let mut x = xl.saturating_sub(1);
                let end = (xr + 1).min(w - 1);
                while x <= end {
                    let idx = nrow_off + x;
                    if visited[idx] != 0 {
                        x += 1;
                        continue;
                    }
                    let (is_core, cov, c_first) = eval_px(x, ny, row_labs[x.clamp(xl, xr)]);
                    if cov > 0 {
                        put!(x, ny, cov);
                    }
                    if !is_core {
                        visited[idx] = 2;
                        x += 1;
                        continue;
                    }
                    let run_l = x;
                    let mut c_run = c_first;
                    let mut x2 = x + 1;
                    while x2 <= end {
                        let idx2 = nrow_off + x2;
                        if visited[idx2] != 0 {
                            break;
                        }
                        let (c2, cov2, c_next) = eval_px(x2, ny, c_run);
                        if cov2 > 0 {
                            put!(x2, ny, cov2);
                        }
                        if !c2 {
                            visited[idx2] = 2;
                            x2 += 1;
                            break;
                        }
                        c_run = c_next;
                        x2 += 1;
                    }
                    visited[nrow_off + run_l] = 1;
                    stack.push((ny, run_l));
                    x = x2;
                }
            }
        }
    }

    if max_x < min_x {
        return (mask, [0, 0, 0, 0]);
    }
    let bbox = [min_x, min_y, max_x - min_x + 1, max_y - min_y + 1];
    (mask, bbox)
}

pub(super) fn pinhole_close(mask: &mut [u8], w: usize, h: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let n = w * h;
    let mut visited = vec![false; n];
    let mut stack: Vec<usize> = Vec::with_capacity((w + h) * 2);

    let push_bg = |idx: usize, visited: &mut [bool], stack: &mut Vec<usize>| {
        if !visited[idx] && mask[idx] == 0 {
            visited[idx] = true;
            stack.push(idx);
        }
    };
    let last_row = (h - 1) * w;
    for x in 0..w {
        push_bg(x, &mut visited, &mut stack);
        push_bg(last_row + x, &mut visited, &mut stack);
    }
    for y in 0..h {
        let row = y * w;
        push_bg(row, &mut visited, &mut stack);
        push_bg(row + w - 1, &mut visited, &mut stack);
    }
    while let Some(idx) = stack.pop() {
        let x = idx % w;
        let y = idx / w;
        if x > 0 {
            let nidx = idx - 1;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if x + 1 < w {
            let nidx = idx + 1;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y > 0 {
            let nidx = idx - w;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y + 1 < h {
            let nidx = idx + w;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
    }

    let mut comp: Vec<usize> = Vec::with_capacity(16);
    for idx in 0..n {
        if mask[idx] > 0 || visited[idx] {
            continue;
        }
        comp.clear();
        stack.clear();
        visited[idx] = true;
        stack.push(idx);
        while let Some(cidx) = stack.pop() {
            comp.push(cidx);
            let cx = cidx % w;
            let cy = cidx / w;
            if cx > 0 {
                let nidx = cidx - 1;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
            if cx + 1 < w {
                let nidx = cidx + 1;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
            if cy > 0 {
                let nidx = cidx - w;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
            if cy + 1 < h {
                let nidx = cidx + w;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
        }
        if comp.len() <= 8 {
            for &cidx in &comp {
                mask[cidx] = 255;
            }
        }
    }
}

pub(super) fn bilinear_sample_u8(data: &[u8], w: usize, h: usize, x: f32, y: f32) -> u8 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let at = |ix: i32, iy: i32| -> f32 {
        let cx = ix.clamp(0, w as i32 - 1) as usize;
        let cy = iy.clamp(0, h as i32 - 1) as usize;
        data[cy * w + cx] as f32
    };
    let v = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + at(x0 + 1, y0) * fx * (1.0 - fy)
        + at(x0, y0 + 1) * (1.0 - fx) * fy
        + at(x0 + 1, y0 + 1) * fx * fy;
    v.round().clamp(0.0, 255.0) as u8
}

pub(super) fn separable_gaussian_blur_u8(data: &[u8], w: usize, h: usize, sigma: f32) -> Vec<u8> {
    if sigma <= 0.0 || w == 0 || h == 0 {
        return data.to_vec();
    }
    let radius = (sigma * 3.0).ceil() as i32;
    let r = radius as usize;
    let mut kernel = Vec::with_capacity(2 * r + 1);
    let mut sum = 0f32;
    for i in -radius..=radius {
        let v = (-(i as f32) * (i as f32) / (2.0 * sigma * sigma)).exp();
        kernel.push(v);
        sum += v;
    }
    for v in kernel.iter_mut() {
        *v /= sum;
    }

    let mut tmp = vec![0f32; w * h];
    let left_end = r.min(w);
    let right_start = w.saturating_sub(r).max(left_end);
    let w_max = w as i32 - 1;
    for y in 0..h {
        let row = &data[y * w..(y + 1) * w];
        let dst = &mut tmp[y * w..(y + 1) * w];
        for (x, slot) in dst.iter_mut().enumerate().take(left_end) {
            let mut acc = 0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = (x as i32 + ki as i32 - radius).clamp(0, w_max) as usize;
                acc += kv * row[sx] as f32;
            }
            *slot = acc;
        }
        for x in left_end..right_start {
            let mut acc = 0f32;
            let win = &row[x - r..x + r + 1];
            for (&kv, &pv) in kernel.iter().zip(win.iter()) {
                acc += kv * pv as f32;
            }
            dst[x] = acc;
        }
        for (x, slot) in dst.iter_mut().enumerate().skip(right_start) {
            let mut acc = 0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = (x as i32 + ki as i32 - radius).clamp(0, w_max) as usize;
                acc += kv * row[sx] as f32;
            }
            *slot = acc;
        }
    }

    let mut out = vec![0u8; w * h];
    let mut acc_row = vec![0f32; w];
    let h_max = h as i32 - 1;
    for y in 0..h {
        acc_row.fill(0.0);
        for (ki, &kv) in kernel.iter().enumerate() {
            let sy = (y as i32 + ki as i32 - radius).clamp(0, h_max) as usize;
            let src_row = &tmp[sy * w..(sy + 1) * w];
            for (a, &v) in acc_row.iter_mut().zip(src_row.iter()) {
                *a += kv * v;
            }
        }
        let dst_row = &mut out[y * w..(y + 1) * w];
        for (d, &a) in dst_row.iter_mut().zip(acc_row.iter()) {
            *d = a.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

pub(super) fn refine_mask_edges(raw: &[u8], w: usize, h: usize, mask: &mut [u8], bbox: [i32; 4]) {
    const R: i32 = 6;
    let bx0 = (bbox[0] - R - 2).max(0) as usize;
    let by0 = (bbox[1] - R - 2).max(0) as usize;
    let bx1 = (bbox[0] + bbox[2] + R + 2).min(w as i32) as usize;
    let by1 = (bbox[1] + bbox[3] + R + 2).min(h as i32) as usize;
    if bx1 <= bx0 + 2 || by1 <= by0 + 2 {
        return;
    }
    let rw = bx1 - bx0;
    let rh = by1 - by0;
    let rn = rw * rh;

    let mut sub = vec![0u8; rn];
    for y in 0..rh {
        let src_off = (by0 + y) * w + bx0;
        sub[y * rw..(y + 1) * rw].copy_from_slice(&mask[src_off..src_off + rw]);
    }

    let mut band = vec![false; rn];
    let mut has_band = false;
    for y in 0..rh {
        let row = &sub[y * rw..(y + 1) * rw];
        for (x, &v) in row.iter().enumerate() {
            if v > 0 && v < 255 {
                has_band = true;
                let y0 = y.saturating_sub(2);
                let y1 = (y + 2).min(rh - 1);
                let x0 = x.saturating_sub(2);
                let x1 = (x + 2).min(rw - 1);
                for ny in y0..=y1 {
                    let brow = &mut band[ny * rw..];
                    brow[x0..=x1].fill(true);
                }
            }
        }
    }
    if !has_band {
        return;
    }

    let mut band_coords: Vec<(usize, usize)> = Vec::new();
    for y in 0..rh {
        let brow = &band[y * rw..(y + 1) * rw];
        for (x, &in_band) in brow.iter().enumerate() {
            if in_band {
                band_coords.push((x, y));
            }
        }
    }

    let lut = srgb_u8_to_linear_lut();
    // Valid alpha is in [0.0, 1.0]; negative sentinel marks uncomputed entries.
    let mut lab_cache = vec![[-1.0f32; 4]; rn];
    let mut grad_cache = vec![-1.0f32; rn];

    let mut get_lab = |lx: usize, ly: usize| -> [f32; 4] {
        let idx = ly * rw + lx;
        let cached = lab_cache[idx];
        if cached[3] >= 0.0 {
            return cached;
        }
        let p = ((by0 + ly) * w + (bx0 + lx)) * 4;
        let v = rgba_to_oklaba_with_lut(lut, raw[p], raw[p + 1], raw[p + 2], raw[p + 3]);
        lab_cache[idx] = v;
        v
    };

    let mut snap_weights = [0f32; 13];
    for (i, slot) in snap_weights.iter_mut().enumerate() {
        let t = i as f32 - R as f32;
        *slot = (-t * t / 18.0).exp();
    }

    let m_at = |lx: i32, ly: i32| -> f32 {
        let cx = lx.clamp(0, rw as i32 - 1) as usize;
        let cy = ly.clamp(0, rh as i32 - 1) as usize;
        sub[cy * rw + cx] as f32 / 255.0
    };
    let mut snapped = sub.clone();
    for &(x, y) in &band_coords {
        let lx = x as i32;
        let ly = y as i32;
        let dx = m_at(lx + 1, ly) - m_at(lx - 1, ly);
        let dy = m_at(lx, ly + 1) - m_at(lx, ly - 1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            continue;
        }
        let (nx, ny) = (-dx / len, -dy / len);
        let mut best_t = 0f32;
        let mut best_g = 0f32;
        for (ti, &sw) in snap_weights.iter().enumerate() {
            let t = ti as f32 - R as f32;
            let sx = (x as f32 + t * nx).round() as i32;
            let sy = (y as f32 + t * ny).round() as i32;
            let cx = sx.clamp(0, rw as i32 - 1) as usize;
            let cy = sy.clamp(0, rh as i32 - 1) as usize;
            let gv = if cx == 0 || cy == 0 || cx + 1 == rw || cy + 1 == rh {
                0.0
            } else {
                let gidx = cy * rw + cx;
                let cached = grad_cache[gidx];
                if cached >= 0.0 {
                    cached
                } else {
                    let cl = get_lab(cx - 1, cy);
                    let cr = get_lab(cx + 1, cy);
                    let cu = get_lab(cx, cy - 1);
                    let cd = get_lab(cx, cy + 1);
                    let mut g = 0f32;
                    for k in 0..4 {
                        g += (cr[k] - cl[k]).abs() + (cd[k] - cu[k]).abs();
                    }
                    let val = g * 0.25;
                    grad_cache[gidx] = val;
                    val
                }
            };
            let g = gv * sw;
            if g > best_g {
                best_g = g;
                best_t = t;
            }
        }
        if best_g > 0.08 && best_t.abs() > 0.5 {
            snapped[y * rw + x] =
                bilinear_sample_u8(&sub, rw, rh, x as f32 - best_t * nx, y as f32 - best_t * ny);
        }
    }

    let mut ws_table = [[0f32; 5]; 5];
    for dy in -2i32..=2 {
        for dx in -2i32..=2 {
            ws_table[(dy + 2) as usize][(dx + 2) as usize] =
                (-((dx * dx + dy * dy) as f32) / 4.5).exp();
        }
    }

    let mut src = snapped;
    let mut cur = src.clone();
    for iter in 0..2 {
        if iter == 1 {
            std::mem::swap(&mut src, &mut cur);
        }
        for &(x, y) in &band_coords {
            let cp = get_lab(x, y);
            let mut num = 0f32;
            let mut den = 0f32;
            let dy_min = -(y.min(2) as i32);
            let dy_max = (rh - 1 - y).min(2) as i32;
            let dx_min = -(x.min(2) as i32);
            let dx_max = (rw - 1 - x).min(2) as i32;
            for dy in dy_min..=dy_max {
                let ny = (y as i32 + dy) as usize;
                let ws_row = &ws_table[(dy + 2) as usize];
                let src_row = &src[ny * rw..];
                for dx in dx_min..=dx_max {
                    let nx = (x as i32 + dx) as usize;
                    let ws = ws_row[(dx + 2) as usize];
                    let cq = get_lab(nx, ny);
                    let mut dc2 = 0f32;
                    for k in 0..4 {
                        let d = cq[k] - cp[k];
                        dc2 += d * d;
                    }
                    let wc = (-dc2 / 0.0072).exp();
                    let wt = ws * wc;
                    num += wt * src_row[nx] as f32;
                    den += wt;
                }
            }
            cur[y * rw + x] = (num / den.max(1e-6)).round().clamp(0.0, 255.0) as u8;
        }
    }

    for y in 0..rh {
        let dst_off = (by0 + y) * w + bx0;
        mask[dst_off..dst_off + rw].copy_from_slice(&cur[y * rw..(y + 1) * rw]);
    }
}

pub(super) fn quick_mask_preview(
    raw: &[u8],
    w: usize,
    _h: usize,
    mask: &[u8],
    bbox: [i32; 4],
) -> Option<Vec<u8>> {
    let (bx, by, bw, bh) = (bbox[0], bbox[1], bbox[2], bbox[3]);
    if bw <= 0 || bh <= 0 {
        return None;
    }
    let scale = 384.0 / (bw.max(bh) as f32);
    let tw = ((bw as f32 * scale).round() as usize).max(1);
    let th = ((bh as f32 * scale).round() as usize).max(1);
    let mut thumb = vec![0u8; tw * th * 4];
    let cov_at = |tx: usize, ty: usize| -> f32 {
        let sx = ((tx as f32 / scale).floor() as i32).clamp(0, bw - 1) as usize;
        let sy = ((ty as f32 / scale).floor() as i32).clamp(0, bh - 1) as usize;
        mask[sy * (bw as usize) + sx] as f32 / 255.0
    };
    let src_at = |tx: usize, ty: usize| -> [u8; 4] {
        let sx = ((tx as f32 / scale).floor() as i32).clamp(0, bw - 1) as usize;
        let sy = ((ty as f32 / scale).floor() as i32).clamp(0, bh - 1) as usize;
        let p = ((by as usize + sy) * w + (bx as usize + sx)) * 4;
        [raw[p], raw[p + 1], raw[p + 2], raw[p + 3]]
    };
    for ty in 0..th {
        for tx in 0..tw {
            let c = cov_at(tx, ty);
            let s = src_at(tx, ty);
            let mut edge = false;
            for (dx, dy) in [(1i32, 0i32), (0, 1)] {
                let nx = (tx as i32 + dx).clamp(0, tw as i32 - 1) as usize;
                let ny = (ty as i32 + dy).clamp(0, th as i32 - 1) as usize;
                let nc = cov_at(nx, ny);
                if (c >= 0.5) != (nc >= 0.5) {
                    edge = true;
                    break;
                }
            }
            let o = (ty * tw + tx) * 4;
            if edge {
                thumb[o..o + 4].copy_from_slice(&[0, 255, 255, 255]);
            } else if c >= 0.5 {
                thumb[o..o + 4].copy_from_slice(&[s[0], s[1], s[2], 255]);
            } else {
                let r = (s[0] as f32 * 0.45 * 0.6 + 255.0 * 0.4) as u8;
                let g = (s[1] as f32 * 0.45 * 0.6) as u8;
                let b = (s[2] as f32 * 0.45 * 0.6 + 255.0 * 0.4) as u8;
                thumb[o..o + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
    }
    yanshi_render::png::encode_png(tw as u32, th as u32, &thumb)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn commit_bitmap_selection(
    ctx: &mut ToolContext<'_>,
    selection_id: &str,
    mask: &mut [u8],
    rw: usize,
    rh: usize,
    feather: f64,
    mode: &str,
    invert: bool,
    refined_edges: bool,
) -> Result<(i32, i32, i32, i32, String, usize, u64)> {
    let mut tb = [rw as i32, rh as i32, -1i32, -1i32];
    for y in 0..rh {
        for x in 0..rw {
            if mask[y * rw + x] > 0 {
                let (ix, iy) = (x as i32, y as i32);
                tb[0] = tb[0].min(ix);
                tb[1] = tb[1].min(iy);
                tb[2] = tb[2].max(ix);
                tb[3] = tb[3].max(iy);
            }
        }
    }
    let (mut bx, mut by, mut bw, mut bh) = if tb[2] < tb[0] {
        (0, 0, 0, 0)
    } else {
        (tb[0], tb[1], tb[2] - tb[0] + 1, tb[3] - tb[1] + 1)
    };

    let feather_baked = feather > 0.0;
    if feather_baked && bw > 0 {
        let pad = feather.ceil() as i32;
        let ex0 = (bx - pad).max(0);
        let ey0 = (by - pad).max(0);
        let ex1 = (bx + bw + pad).min(rw as i32);
        let ey1 = (by + bh + pad).min(rh as i32);
        let (ew, eh) = ((ex1 - ex0) as usize, (ey1 - ey0) as usize);
        let mut expanded = vec![0u8; ew * eh];
        for y in 0..eh {
            let src_off = ((ey0 as usize) + y) * rw + (ex0 as usize);
            expanded[y * ew..(y + 1) * ew].copy_from_slice(&mask[src_off..src_off + ew]);
        }
        let blurred = separable_gaussian_blur_u8(&expanded, ew, eh, (feather / 2.0) as f32);
        for y in 0..eh {
            let dst_off = ((ey0 as usize) + y) * rw + (ex0 as usize);
            mask[dst_off..dst_off + ew].copy_from_slice(&blurred[y * ew..(y + 1) * ew]);
        }
        bx = ex0;
        by = ey0;
        bw = ex1 - ex0;
        bh = ey1 - ey0;
    }

    let (blob_str, png_len) = if bw > 0 && bh > 0 {
        let mut cropped = vec![0u8; (bw * bh) as usize];
        for y in 0..bh as usize {
            let src_off = ((by as usize) + y) * rw + (bx as usize);
            cropped[y * (bw as usize)..(y + 1) * (bw as usize)]
                .copy_from_slice(&mask[src_off..src_off + (bw as usize)]);
        }
        let png =
            yanshi_render::png::encode_png_l8(bw as u32, bh as u32, &cropped).ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    "内存 PNG 编码失败（尺寸或缓冲长度不合法）"
                )
            })?;
        let png_len = png.len();
        let blob_hash = ctx.workspace.store().put(&png)?;
        let blob_str = blob_hash.to_string();
        yanshi_render::selection::register_bitmap_mask(
            blob_str.clone(),
            Arc::new(yanshi_render::selection::DecodedBitmapMask {
                width: bw as u32,
                height: bh as u32,
                data: cropped,
            }),
        );
        (blob_str, png_len)
    } else {
        (String::new(), 0)
    };

    if mode != "new" {
        let state = document_state(ctx)?;
        if let Some(existing) = state.selections.get(selection_id) {
            let old_json = existing.shape.clone();
            let new_json = json!({
                "kind": "bitmap",
                "bbox": [bx, by, bw, bh],
                "blob": blob_str,
                "feather_baked": feather_baked,
            });
            match merge_selection_shapes(ctx, &old_json, &new_json, mode)? {
                Some((mb, mblob, mlen)) => {
                    let merged_shape = json!({
                        "kind": "bitmap",
                        "bbox": mb,
                        "blob": mblob,
                        "feather_baked": feather_baked,
                    });
                    let payload = json!({
                        "selection_id": selection_id,
                        "shape": merged_shape,
                        "feather": 0.0,
                        "mode": mode,
                        "invert": invert,
                        "refined_edges": refined_edges,
                        "blobs": [mblob],
                        "refs": { "blobs": [mblob] },
                        "merged_from": mode,
                        "merged_bytes": mlen,
                    });
                    let _result = ctx.commit(AtomKind::CreateSelection, payload)?;
                    return Ok((mb[0], mb[1], mb[2], mb[3], mblob, mlen, _result.seq));
                }
                None => {
                    return Err(crate::tools::err_detail!(InvalidArgument, format!("mode={mode} 的合并结果是**空选区**（旧选区与新智能掩膜没有重叠）⇒ 没有可提交的选区。若你要的是清空，请用 delete_selection。" )))
                }
            }
        }
    }

    let payload = json!({
        "selection_id": selection_id,
        "shape": {
            "kind": "bitmap",
            "bbox": [bx, by, bw, bh],
            "blob": blob_str,
            "feather_baked": feather_baked,
        },
        "feather": 0.0,
        "mode": mode,
        "invert": invert,
        "refined_edges": refined_edges,
        "blobs": [blob_str],
        "refs": { "blobs": [blob_str] },
    });
    let _result = ctx.commit(AtomKind::CreateSelection, payload)?;
    Ok((bx, by, bw, bh, blob_str, png_len, _result.seq))
}

pub(super) fn write_smart_select(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let selection_id = optional_str(args, "selection_id").unwrap_or_else(|| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("sel_wand_{n}")
    });
    let mut seeds: Vec<(f64, f64)> = Vec::new();
    if let Some(pair) = args.get("seed").and_then(Value::as_array) {
        if let (Some(x), Some(y)) = (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) {
            seeds.push((x, y));
        }
    }
    if let Some(list) = args.get("seeds").and_then(Value::as_array) {
        for item in list {
            if let Some(pair) = item.as_array() {
                if let (Some(x), Some(y)) = (
                    pair.first().and_then(Value::as_f64),
                    pair.get(1).and_then(Value::as_f64),
                ) {
                    seeds.push((x, y));
                }
            }
        }
    }
    if seeds.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "smart_select 需要 seed: [x, y]（或 seeds: [[x, y], ...]）".to_owned()
        ));
    }
    let tolerance = args.get("tolerance").and_then(Value::as_f64).unwrap_or(0.2);
    if !(0.0..=1.0).contains(&tolerance) {
        crate::tools::bail_invalid!("tolerance 必须在 [0, 1] 内，得到 {tolerance}");
    }
    let contiguous = args
        .get("contiguous")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let refine_edges = args
        .get("refine_edges")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let layer_id = optional_str(args, "layer_id");
    if let Some(layer_id) = layer_id.as_deref() {
        require_smart_layer_alive(ctx, layer_id)?;
    }
    let mode = optional_str(args, "mode").unwrap_or_else(|| "new".to_owned());
    if !["new", "add", "subtract", "intersect"].contains(&mode.as_str()) {
        crate::tools::bail_invalid!("mode 必须是 new/add/subtract/intersect，得到 {mode}");
    }
    let feather = args.get("feather").and_then(Value::as_f64).unwrap_or(0.0);
    if !(0.0..=512.0).contains(&feather) || !feather.is_finite() {
        crate::tools::bail_invalid!("feather 必须在 [0, 512] 内，得到 {feather}");
    }
    let want_preview = args
        .get("preview")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let state = document_state(ctx)?;
    let (canvas_w, canvas_h) = (state.width as usize, state.height as usize);
    if canvas_w == 0 || canvas_h == 0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "画布尺寸为 0，无法选取".to_owned()
        ));
    }
    for (sx, sy) in &seeds {
        if !(0.0 <= *sx && *sx < canvas_w as f64 && 0.0 <= *sy && *sy < canvas_h as f64) {
            crate::tools::bail_invalid!(
                "seed [{sx}, {sy}] 不在画布 [0, 0, {canvas_w}, {canvas_h}] 内"
            );
        }
    }
    let region = Bbox::new(0.0, 0.0, canvas_w as f64, canvas_h as f64);
    let (rw, rh, raw) = match &layer_id {
        Some(lid) => ctx
            .workspace
            .render_region_raw_layer(&ctx.doc_id, region, lid)?,
        None => ctx.workspace.render_region_raw(&ctx.doc_id, region)?,
    };
    let (rw, rh) = (rw as usize, rh as usize);
    if raw.len() < rw * rh * 4 {
        return Err(crate::tools::err_detail!(
            Degraded,
            format!(
                "render_region_raw 返回字节不足：{rw}×{rh} 需要 {}，实际 {}",
                rw * rh * 4,
                raw.len()
            )
        ));
    }
    let (s0x, s0y) = (seeds[0].0.floor() as usize, seeds[0].1.floor() as usize);
    let s0p = (s0y.min(rh - 1) * rw + s0x.min(rw - 1)) * 4;
    let seed_rgba = [raw[s0p], raw[s0p + 1], raw[s0p + 2], raw[s0p + 3]];

    let mut mask = vec![0u8; rw * rh];
    let mut union_bbox = [0i32, 0i32, 0i32, 0i32];
    let mut any = false;
    for (sx, sy) in &seeds {
        let ix = (sx.floor() as usize).min(rw - 1);
        let iy = (sy.floor() as usize).min(rh - 1);
        let (m, b) = magic_wand_scanline(&raw, rw, rh, ix, iy, tolerance, contiguous);
        if b[2] > 0 && b[3] > 0 {
            for (dst, src) in mask.iter_mut().zip(m.iter()) {
                if *src > *dst {
                    *dst = *src;
                }
            }
            if !any {
                union_bbox = b;
                any = true;
            } else {
                union_bbox[0] = union_bbox[0].min(b[0]);
                union_bbox[1] = union_bbox[1].min(b[1]);
                let x1 = (union_bbox[0] + union_bbox[2]).max(b[0] + b[2]);
                let y1 = (union_bbox[1] + union_bbox[3]).max(b[1] + b[3]);
                union_bbox[2] = x1 - union_bbox[0];
                union_bbox[3] = y1 - union_bbox[1];
            }
        }
    }
    pinhole_close(&mut mask, rw, rh);

    if refine_edges && any {
        refine_mask_edges(&raw, rw, rh, &mut mask, union_bbox);
    }

    let (bx, by, bw, bh, _blob_str, png_len, atom_seq) = commit_bitmap_selection(
        ctx,
        &selection_id,
        &mut mask,
        rw,
        rh,
        feather,
        &mode,
        false,
        refine_edges,
    )?;

    let mut selected_area = 0f64;
    for &v in &mask {
        selected_area += f64::from(v) / 255.0;
    }
    let bbox_area = (bw.max(0) * bh.max(0)) as f64;
    let bbox_fill_ratio = if bbox_area > 0.0 {
        selected_area / bbox_area
    } else {
        0.0
    };
    let canvas_coverage_ratio = selected_area / (canvas_w * canvas_h) as f64;
    let (de_max, _, _, _) = wand_thresholds(tolerance);
    let mut diagnostic_warning: Option<String> = None;
    if !any {
        diagnostic_warning = Some(
            "选区面积为 0：种子点颜色在容差内无连通区域，可能 tolerance 过低或点中了孤立像素"
                .to_owned(),
        );
    } else if canvas_coverage_ratio > 0.85 {
        diagnostic_warning = Some(
            "选区覆盖了超过 85% 的画布，可能发生了边缘漏出（leak），建议降低 tolerance 或检查线稿缺口".to_owned(),
        );
    } else if selected_area < 16.0 {
        diagnostic_warning = Some(
            "选区面积不足 16 像素，可能点中了孤立噪点或 tolerance 过低，建议调高 tolerance 至 0.20~0.35".to_owned(),
        );
    }

    let mut preview_blob: Option<String> = None;
    if want_preview && bw > 0 && bh > 0 {
        if let Some(png) = quick_mask_preview(&raw, rw, rh, &mask, [bx, by, bw, bh]) {
            if let Ok(hash) = ctx.workspace.store().put(&png) {
                preview_blob = Some(hash.to_string());
            }
        }
    }

    Ok(json!({
        "ok": true,
        "selection_id": selection_id,
        "bbox": [bx, by, bw, bh],
        "selected_area_px": selected_area,
        "bbox_fill_ratio": bbox_fill_ratio,
        "canvas_coverage_ratio": canvas_coverage_ratio,
        "seed_color_rgba": seed_rgba,
        "effective_delta_e": de_max,
        "chain_step_delta_e": WAND_CHAIN_STEP_RATIO * de_max,
        "refined_edges": refine_edges,
        "blob_bytes": png_len,
        "diagnostic_warning": diagnostic_warning,
        "preview_blob": preview_blob,
        "atom_seq": atom_seq,
    }))
}

pub(super) type Affine2x3 = [f64; 6];

#[cfg(test)]
mod tests {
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
                oklaba_dist_sq(rgba_to_oklaba(col[0], col[1], col[2], 255), seed_lab).sqrt()
                    > de_max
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
}
