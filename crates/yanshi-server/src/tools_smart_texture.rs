//! `smart_texture` 纹理笔触规划与执行子模块。

use super::*;

pub(in crate::tools) struct TextureXorShift(pub(in crate::tools) u64);
impl TextureXorShift {
    pub(in crate::tools) fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 11) as f64) / ((1u64 << 53) as f64)
    }
    pub(in crate::tools) fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }
    /// 近似高斯（与各 smart_* 内 `XorShift64::gaussian` 同实现：3 个 uniform 平均）。
    pub(in crate::tools) fn gaussian(&mut self) -> f64 {
        (self.next_f64() + self.next_f64() + self.next_f64()) / 3.0 * 2.0 - 1.0
    }
}

#[derive(Clone, Copy)]
pub(in crate::tools) struct TextureProfile {
    pub(in crate::tools) len_mult: f64,   // 笔触长度倍数 m = L / size
    pub(in crate::tools) jitter: f64,     // 网格抖动率 0..1
    pub(in crate::tools) cluster: f64,    // 低频簇状聚集强度 0..1
    pub(in crate::tools) scatter: f64,    // scatter_texture 参数
    pub(in crate::tools) tremor: f64,     // hand_tremor 参数
    pub(in crate::tools) base_alpha: f64, // 建议最大不透明度（Alpha 永不超此值）
    pub(in crate::tools) pair_offset_mult: f64, // ④ fold 偶极子：亮暗笔法向间距 = pair_offset_mult × size（其余材质 0.0）
    pub(in crate::tools) dark_l_shift: f64,     // ④ fold 偶极子：暗笔明度偏移（其余材质 0.0）
    pub(in crate::tools) light_l_shift: f64,    // ④ fold 偶极子：亮笔明度偏移（其余材质 0.0）
}

pub(in crate::tools) fn get_texture_profile(texture_type: &str) -> TextureProfile {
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

pub(in crate::tools) fn texture_target_strokes(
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
pub(in crate::tools) fn collect_texture_seeds(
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
pub(in crate::tools) fn build_texture_stroke_points(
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

pub(in crate::tools) fn point_seg_dist(
    px: f64,
    py: f64,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-12 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    ((px - (ax + t * dx)).powi(2) + (py - (ay + t * dy)).powi(2)).sqrt()
}

pub(in crate::tools) struct PlannedTextureStroke {
    pub(in crate::tools) points: Vec<(f64, f64, f64)>, // (x, y, pressure)，已做形状内缩过滤
    pub(in crate::tools) size: f64,
    pub(in crate::tools) scatter: f64,
    pub(in crate::tools) tremor: f64,
    pub(in crate::tools) color: [f64; 4],
}

pub(in crate::tools) fn fold_dipole_colors(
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
pub(in crate::tools) fn plan_texture_strokes(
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

pub(in crate::tools) fn write_smart_texture(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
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
