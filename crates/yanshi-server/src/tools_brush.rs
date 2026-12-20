//! **笔刷落笔工具**（`brush_stroke`）。

use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct BrushSensors {
    /// 笔尖倾斜 X 分量（-1..1，与引擎 `stroke_to` 的 xtilt 同口径）。
    pub xtilt: f32,
    /// 笔尖倾斜 Y 分量（-1..1）。
    pub ytilt: f32,
    /// 笔杆旋转（度，0..360）⇒ 引擎 `barrel_rotation` 输入。
    pub barrel_rotation_deg: f32,
    /// 视图缩放（`log(倍率)`，1 倍 = 0）⇒ 引擎 `viewzoom` 输入。
    pub viewzoom: f32,
}

pub(super) fn brush_sensors_from_value(value: &Value) -> Result<BrushSensors> {
    let Some(obj) = value.as_object() else {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "sensors 必须是对象 {xtilt, ytilt, twist_deg, viewzoom}（都可省略）".to_string()
        ));
    };
    let field = |key: &str, lo: f64, hi: f64| -> Result<f32> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(0.0),
            Some(raw) => {
                let Some(v) = raw.as_f64() else {
                    crate::tools::bail_invalid!("sensors.{key} 必须是数字");
                };
                if !v.is_finite() || !(lo..=hi).contains(&v) {
                    crate::tools::bail_invalid!(
                        "sensors.{key} 必须在 {lo}..{hi}（给了 {v}）⇒ 越界不静默夹紧"
                    );
                }
                Ok(v as f32)
            }
        }
    };
    Ok(BrushSensors {
        xtilt: field("xtilt", -1.0, 1.0)?,
        ytilt: field("ytilt", -1.0, 1.0)?,
        barrel_rotation_deg: field("twist_deg", 0.0, 360.0)?,
        viewzoom: field("viewzoom", -8.0, 8.0)?,
    })
}

fn color_has_alpha(value: &Value) -> bool {
    if let Some(object) = value.as_object() {
        return object.contains_key("a");
    }
    value.as_array().is_some_and(|items| items.len() == 4)
}

fn color_alpha_factor(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<f64> {
    if let Some(object) = value.as_object() {
        let a = object.get("a")?.as_u64()?;
        return Some(a.min(255) as f64 / 255.0);
    }
    let items = value.as_array()?;
    if items.len() != 4 {
        return None;
    }
    let numbers: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
    if numbers.len() != 4 {
        return None;
    }
    let a = numbers[3];
    if space == Some(yanshi_render::color::ColorSpace::Linear) {
        return Some(a.clamp(0.0, 1.0));
    }
    if numbers.iter().any(|component| *component > 1.0) {
        if a == 1.0 {
            Some(1.0)
        } else {
            Some(a.clamp(0.0, 255.0) / 255.0)
        }
    } else {
        Some(a.clamp(0.0, 1.0))
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_and_commit_brush_segment(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    seg_points: &[(f64, f64, f64)],
    seg_tilts: Option<&[(f32, f32)]>,
    seg_widths: Option<&[f64]>,
    seg_dtimes: &[f64],
    seg_points_source: &Value,
    seg_times_source: &Value,
    seg_smooth: bool,
    seg_glaze_opacity: Option<f64>,
    seg_brush_params: Option<&Value>,
    seg_color_mixing: yanshi_render::color::ColorMixing,
    seg_sensors: BrushSensors,
    seg_color_space: Option<yanshi_render::color::ColorSpace>,
    seg_symmetry: yanshi_render::Symmetry,
    seg_group_id: Option<&str>,
    seg_force_fresh_object: bool,
) -> Result<BrushSegmentPainted> {
    let mut clipped_away = 0usize;
    let mut clip_coverage: Option<f64> = None;
    let seg_brush_name = require_str(args, "brush")?;
    let layer_id =
        require_str(args, "layer_id").map_err(|error| missing_layer_id_with_layers(ctx, error))?;
    let size_source = args.get("size").cloned().unwrap_or(Value::Null);
    let color_source = args.get("color").cloned().unwrap_or(Value::Null);
    let color_to_source = args.get("color_to").cloned().unwrap_or(Value::Null);
    let smooth_source = json!(seg_smooth);
    let opacity_source = args.get("opacity").cloned().unwrap_or(Value::Null);
    let hardness_source = args.get("hardness").cloned().unwrap_or(Value::Null);
    let symmetry_name = optional_str(args, "symmetry").unwrap_or_else(|| "none".to_owned());
    let sensors_source = args.get("sensors").cloned().unwrap_or(Value::Null);
    if let Some(group_id) = seg_group_id {
        ctx.pending_group_id = Some(group_id.to_owned());
    }
    // GAP-02: pickup_color — 蘸取目标图层起笔处底色混入笔锋
    let pickup_strength = match args.get("pickup_color") {
        Some(Value::Bool(true)) => 0.35_f64,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
        _ => 0.0_f64,
    };
    let pickup_color_override: Option<Value> = if pickup_strength > 0.0 && !seg_points.is_empty() {
        sample_pickup_color_override(
            ctx,
            &layer_id,
            seg_points,
            args.get("size").and_then(Value::as_f64),
            args.get("color"),
            seg_color_space,
            pickup_strength,
        )
    } else {
        None
    };
    // 墨分五色快捷预设（焦/浓/重/淡/清）
    let ink_tone_resolved = match optional_str(args, "ink_tone") {
        Some(tone) => Some(resolve_ink_tone_preset(&tone)?),
        None => None,
    };
    let ink_load_cfg = parse_ink_load_config(args, seg_color_space)?;
    let wet_ink_cfg = parse_wet_ink_config(ctx, args, &layer_id)?;
    let accum_mode = StrokeAccumMode::parse(optional_str(args, "stroke_accum_mode").as_deref())?;
    let ink_blend_mode = InkBlendMode::parse(optional_str(args, "blend_mode").as_deref())?;
    let corner_pivot_flare = args
        .get("corner_pivot_flare")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let mut extra_pad_px = wet_ink_cfg
        .as_ref()
        .map(|w| {
            let base = (w.bleed_radius_px * 1.5 + 6.0).clamp(4.0, 48.0);
            if matches!(w.po_mo, PoMoMode::NongPoDan | PoMoMode::DanPoNong) {
                base.max(w.pomo_spread_px + 12.0).min(56.0)
            } else {
                base
            }
        })
        .unwrap_or(0.0);
    if corner_pivot_flare > 0.005 {
        let base_r = args
            .get("size")
            .and_then(Value::as_f64)
            .map(|s| s * 0.5)
            .unwrap_or(12.0);
        extra_pad_px =
            extra_pad_px.max((base_r * 0.45 * corner_pivot_flare + 4.0).clamp(4.0, 32.0));
    }

    let fallback_ink_color = ink_tone_resolved.as_ref().map(|(c, _, _)| c.clone());
    let ink_load_base_color = ink_load_cfg.as_ref().map(|cfg| {
        json!({
            "r": cfg.tip_rgb[0].round() as u8,
            "g": cfg.tip_rgb[1].round() as u8,
            "b": cfg.tip_rgb[2].round() as u8,
        })
    });
    let normalized_arg_color = args
        .get("color")
        .filter(|v| !v.is_null())
        .map(normalize_chinese_color_value);
    let normalized_arg_color_to = args
        .get("color_to")
        .filter(|v| !v.is_null())
        .map(|v| normalize_chinese_color_value(v).0);
    let chinese_pigment_granulation = normalized_arg_color
        .as_ref()
        .and_then(|(_, pig)| pig.map(|p| p.granulation))
        .unwrap_or(0.0);
    let effective_color = pickup_color_override
        .as_ref()
        .or_else(|| normalized_arg_color.as_ref().map(|(v, _)| v))
        .or(fallback_ink_color.as_ref())
        .or(ink_load_base_color.as_ref());
    let effective_opacity =
        seg_glaze_opacity.or_else(|| ink_tone_resolved.as_ref().map(|(_, op, _)| *op));

    // P1-2：若提供了逐点显式像素直径 width/widths，则构造精确对数半径映射并重映射压力，确保逐点粗细 100% 精准落地
    let (explicit_width_range, remapped_points_owned) =
        if let Some(ws) = seg_widths.filter(|w| !w.is_empty() && w.len() == seg_points.len()) {
            let w_min = ws.iter().copied().fold(f64::INFINITY, f64::min).max(1.0);
            let w_max = ws.iter().copied().fold(0.0_f64, f64::max).max(w_min);
            let span = (w_max / w_min).ln();
            let mapped: Vec<(f64, f64, f64)> = seg_points
                .iter()
                .zip(ws.iter())
                .map(|(&(x, y, _), &w)| {
                    let p = if span > 1e-4 {
                        (0.05 + 0.95 * ((w.max(1.0) / w_min).ln() / span)).clamp(0.05, 1.0)
                    } else {
                        1.0
                    };
                    (x, y, p)
                })
                .collect();
            (Some((w_min, w_max)), Some(mapped))
        } else {
            (None, None)
        };
    let effective_size = explicit_width_range
        .map(|(_, w_max)| w_max)
        .or_else(|| args.get("size").and_then(Value::as_f64));
    let effective_points = remapped_points_owned.as_deref().unwrap_or(seg_points);
    let dab_profile = DabProfile::parse(optional_str(args, "dab_profile").as_deref())?;

    let paint = paint_brush_ext(
        ctx,
        &seg_brush_name,
        effective_points,
        seg_tilts,
        effective_size,
        explicit_width_range,
        effective_color,
        normalized_arg_color_to
            .as_ref()
            .or_else(|| args.get("color_to")),
        effective_opacity,
        args.get("hardness").and_then(Value::as_f64),
        true,
        Some(&layer_id),
        seg_brush_params,
        seg_color_mixing,
        seg_dtimes,
        None,
        seg_sensors,
        seg_color_space,
        extra_pad_px,
        accum_mode,
    )?;
    let BrushPaint {
        name,
        x0,
        y0,
        width,
        height,
        mut rgba,
        steps,
        painted,
        max_delta,
        delta_distribution,
        fed_base,
        short_stroke_hint,
        is_erase,
        brush_params_report,
    } = paint;
    let composite_started = std::time::Instant::now();
    if let Some(id) = optional_str(args, "clip_to_selection").filter(|s| !s.trim().is_empty()) {
        let state = document_state(ctx)?;
        let fast_mask: Option<std::sync::Arc<PrecomputedClipMask>> = ctx
            .cached_clip_mask
            .clone()
            .and_then(|(cid, m)| if cid == id { Some(m) } else { None });
        let want_combined = id.as_str() == "combined" || {
            let mut count = 0usize;
            let mut has_chain = false;
            for s in state.selections.values().filter(|s| !s.is_deleted()) {
                count += 1;
                if s.mode != "new" {
                    has_chain = true;
                }
            }
            matches!(id.as_str(), "1" | "true" | "latest" | "all") && count >= 2 && has_chain
        };
        let combined_set: Option<yanshi_render::selection::SelectionSet> = if want_combined {
            let mut ordered: Vec<_> = state
                .selections
                .values()
                .filter(|s| !s.is_deleted())
                .collect();
            ordered.sort_by(|a, b| a.created_by.as_str().cmp(b.created_by.as_str()));
            let mut set = yanshi_render::selection::SelectionSet::new();
            for s in ordered {
                set.push(yanshi_render::selection::SelectionShape::from_selection(s));
            }
            Some(set)
        } else {
            None
        };
        let alive: Vec<(String, yanshi_core::Bbox)> = state
            .selections
            .iter()
            .filter(|(_, selection)| !selection.is_deleted())
            .filter_map(|(selection_id, selection)| {
                let owned_bbox;
                let bbox = match selection.shape.get("bbox") {
                    Some(bbox) => bbox,
                    None => {
                        let num = |k: &str| selection.shape.get(k).and_then(Value::as_f64);
                        let wh = |k1: &str, k2: &str| num(k1).or_else(|| num(k2));
                        if let (Some(x), Some(y), Some(w), Some(h)) =
                            (num("x"), num("y"), wh("w", "width"), wh("h", "height"))
                        {
                            owned_bbox = json!({"x": x, "y": y, "w": w, "h": h});
                            &owned_bbox
                        } else if let (Some(cx), Some(cy), Some(rx), Some(ry)) =
                            (num("cx"), num("cy"), num("rx"), num("ry"))
                        {
                            owned_bbox =
                                json!({"x": cx - rx, "y": cy - ry, "w": rx * 2.0, "h": ry * 2.0});
                            &owned_bbox
                        } else if selection.shape.get("kind").and_then(Value::as_str)
                            == Some("bitmap")
                        {
                            let num = |k: &str| selection.shape.get(k).and_then(Value::as_f64);
                            let (w, h) = (num("width"), num("height"));
                            match (w, h) {
                                (Some(w), Some(h)) if w > 0.0 && h > 0.0 => {
                                    owned_bbox = json!({"x": 0.0, "y": 0.0, "w": w, "h": h});
                                }
                                _ => {
                                    owned_bbox = json!({
                                        "x": 0.0, "y": 0.0,
                                        "w": state.width as f64, "h": state.height as f64,
                                    });
                                }
                            }
                            &owned_bbox
                        } else if selection.shape.get("subpaths").is_some()
                            || selection.shape.get("d").is_some()
                        {
                            let geometry: Option<Value> =
                                if let Some(subpaths) = selection.shape.get("subpaths") {
                                    Some(json!({
                                        "subpaths": subpaths,
                                        "fill_rule": selection.shape.get("fill_rule")
                                            .cloned()
                                            .unwrap_or_else(|| json!("evenodd")),
                                    }))
                                } else {
                                    selection
                                        .shape
                                        .get("d")
                                        .and_then(Value::as_str)
                                        .and_then(|d| crate::tools::parse_svg_d(d).ok())
                                        .map(|subpaths| json!({"subpaths": subpaths}))
                                };
                            let parsed = geometry.and_then(|g| {
                                yanshi_render::object::parse_path_subpaths(&g).ok()
                            })?;
                            let (ax, ay, bx, by) =
                                yanshi_render::object::path_control_bbox(&parsed.subpaths)?;
                            owned_bbox = json!({"x": ax, "y": ay, "w": bx - ax, "h": by - ay});
                            &owned_bbox
                        } else {
                            let points = selection.shape.get("points")?.as_array()?;
                            let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
                            let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                            for point in points {
                                let pair = point.as_array()?;
                                let x = pair.first()?.as_f64()?;
                                let y = pair.get(1)?.as_f64()?;
                                ax = ax.min(x);
                                ay = ay.min(y);
                                bx = bx.max(x);
                                by = by.max(y);
                            }
                            if !ax.is_finite() || !bx.is_finite() {
                                return None;
                            }
                            owned_bbox = json!({"x": ax, "y": ay, "w": bx - ax, "h": by - ay});
                            &owned_bbox
                        }
                    }
                };
                let parsed = bbox
                    .as_array()
                    .and_then(|values| {
                        Some(yanshi_core::Bbox::new(
                            values.first()?.as_f64()?,
                            values.get(1)?.as_f64()?,
                            values.get(2)?.as_f64()?,
                            values.get(3)?.as_f64()?,
                        ))
                    })
                    .or_else(|| yanshi_core::Bbox::from_value(bbox));
                let number = |key: &str| bbox.get(key).and_then(Value::as_f64).unwrap_or(0.0);
                let bbox_value = match parsed {
                    Some(value) => value,
                    None => {
                        yanshi_core::Bbox::new(number("x"), number("y"), number("w"), number("h"))
                    }
                };
                Some((selection_id.clone(), bbox_value))
            })
            .collect();
        let wanted = matches!(id.as_str(), "1" | "true" | "latest" | "all");
        let picked = if (combined_set.is_some() && id.as_str() == "combined") || wanted {
            alive.last().cloned()
        } else {
            alive.iter().find(|(name, _)| name == &id).cloned()
        };
        let Some((name, bbox)) = picked else {
            return Err(crate::tools::err_detail!(
                ReferenceNotFound,
                format!(
                    "找不到可裁剪的选区 {id} ⇒ 现有：{}（也可用 \"latest\" 取最新那个 ✓）",
                    if alive.is_empty() {
                        "（一个都没有 ✓）".to_string()
                    } else {
                        alive
                            .iter()
                            .map(|(name, _)| name.clone())
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                )
            ));
        };
        let clip = yanshi_core::Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64);
        let coverage = if let Some(mask) = fast_mask {
            let gw = width.max(1) as u32;
            let gh = height.max(1) as u32;
            let mut data = vec![0.0f32; (gw * gh) as usize];
            for (i, v) in data.iter_mut().enumerate() {
                let px = x0 + (i % gw as usize) as i32;
                let py = y0 + (i / gw as usize) as i32;
                let cx = px - mask.x0;
                let cy = py - mask.y0;
                *v = if cx >= 0 && cy >= 0 && (cx as u32) < mask.width && (cy as u32) < mask.height
                {
                    mask.data[cy as usize * mask.width as usize + cx as usize]
                } else {
                    0.0
                };
            }
            Some(yanshi_render::geometry::Coverage {
                bbox: clip,
                width: gw,
                height: gh,
                data,
            })
        } else if combined_set.is_none() {
            let sel = state.selections.get(&name);
            let (coverage, skip_post) = if let Some(sel) = sel.filter(|s| !s.patches.is_empty()) {
                let load_blob = |h: &str| {
                    h.parse::<yanshi_core::BlobHash>()
                        .ok()
                        .and_then(|hash| ctx.workspace.store().get(&hash).ok())
                };
                let compiled = yanshi_render::selection::CompiledMask::build(
                    sel,
                    state.width as i32,
                    state.height as i32,
                    &load_blob,
                );
                let gw = width.max(1) as u32;
                let gh = height.max(1) as u32;
                let mut data = vec![0.0f32; (gw * gh) as usize];
                for (i, v) in data.iter_mut().enumerate() {
                    let px = x0 + (i % gw as usize) as i32;
                    let py = y0 + (i / gw as usize) as i32;
                    *v = compiled.sample(px, py);
                }
                (
                    yanshi_render::geometry::Coverage {
                        bbox: clip,
                        width: gw,
                        height: gh,
                        data,
                    },
                    true,
                )
            } else {
                let shape = sel.map(|s| s.shape.clone()).unwrap_or(Value::Null);
                let shape_kind = shape.get("kind").and_then(Value::as_str).unwrap_or("rect");
                let shape_points: Vec<(f64, f64)> = shape
                    .get("points")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                let pair = item.as_array()?;
                                Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let coverage = match shape_kind {
                    "polygon" if shape_points.len() >= 3 => {
                        yanshi_render::geometry::polygon_coverage_clipped(&shape_points, 4, &clip)
                    }
                    "ellipse" => yanshi_render::geometry::ellipse_coverage_clipped(bbox, 4, &clip),
                    "bitmap" => {
                        let gw = width.max(1) as u32;
                        let gh = height.max(1) as u32;
                        let mut data = vec![0.0f32; (gw * gh) as usize];
                        if let Some(sel) = sel {
                            let report = yanshi_render::selection::ensure_bitmap_masks_registered(
                                &[&sel.shape],
                                &|h| {
                                    h.parse::<yanshi_core::BlobHash>()
                                        .ok()
                                        .and_then(|hash| ctx.workspace.store().get(&hash).ok())
                                },
                            );
                            if let Some(blob) = report.failed.first() {
                                crate::tools::bail_invalid!("位图选区的蒙版 blob 解不开：{blob} ⇒ 支持 **8 位灰度 PNG**、**RGBA PNG（取 alpha）**、**raw RGBA（w×h×4，取 alpha）**、**raw L8（w×h）**；raw 形态必须在 shape 里给 `width`/`height` ✓ —— 以前这里**静默**当成「什么都没选」⇒ `ok:true` 而一个像素不落 ✗" );
                            }
                            let shape =
                                yanshi_render::selection::SelectionShape::from_selection(sel);
                            for (i, v) in data.iter_mut().enumerate() {
                                let px = x0 as f64 + (i % gw as usize) as f64;
                                let py = y0 as f64 + (i / gw as usize) as f64;
                                *v = shape.coverage(px, py);
                            }
                        }
                        yanshi_render::geometry::Coverage {
                            bbox: clip,
                            width: gw,
                            height: gh,
                            data,
                        }
                    }
                    "path" => {
                        let geometry: Option<Value> = if let Some(subpaths) = shape.get("subpaths")
                        {
                            Some(json!({
                                "subpaths": subpaths,
                                "fill_rule": shape.get("fill_rule")
                                    .cloned()
                                    .unwrap_or_else(|| json!("evenodd")),
                            }))
                        } else {
                            shape
                                .get("d")
                                .and_then(Value::as_str)
                                .and_then(|d| crate::tools::parse_svg_d(d).ok())
                                .map(|subpaths| json!({"subpaths": subpaths}))
                        };
                        let fallback =
                            || yanshi_render::geometry::rect_coverage_clipped(bbox, &clip);
                        match geometry
                            .and_then(|g| yanshi_render::object::parse_path_subpaths(&g).ok())
                        {
                            Some(parsed) => yanshi_render::geometry::path_coverage_clipped(
                                &parsed.subpaths,
                                4,
                                &clip,
                                parsed.fill_rule,
                            ),
                            None => fallback(),
                        }
                    }
                    _ => yanshi_render::geometry::rect_coverage_clipped(bbox, &clip),
                };
                (coverage, false)
            };
            let mut coverage = coverage;
            if !skip_post {
                if let Some(sel) = sel {
                    if sel.invert {
                        for v in coverage.data.iter_mut() {
                            *v = 1.0 - *v;
                        }
                    }
                    if sel.feather > 0.0 {
                        let radius = (sel.feather / 2.0).round().max(1.0) as u32;
                        box_blur_coverage(&mut coverage, radius);
                    }
                }
            }
            Some(coverage)
        } else {
            None
        };
        let invert_selection = state
            .selections
            .get(&name)
            .map(|s| s.invert)
            .unwrap_or(false);
        let mut dropped = 0usize;
        for index in (0..rgba.len()).step_by(4) {
            let pixel = index / 4;
            let step = width.max(1);
            let document_x = f64::from(x0) + (pixel % step) as f64;
            let document_y = f64::from(y0) + (pixel / step) as f64;
            let inside = if let Some(set) = combined_set.as_ref() {
                f64::from(set.coverage(document_x, document_y)).clamp(0.0, 1.0)
            } else if let Some(coverage) = coverage.as_ref() {
                let column = (document_x - coverage.bbox.x).floor();
                let row = (document_y - coverage.bbox.y).floor();
                let inside_bounds = column >= 0.0
                    && row >= 0.0
                    && column < coverage.width as f64
                    && row < coverage.height as f64;
                if inside_bounds {
                    f64::from(
                        coverage.data[row as usize * coverage.width as usize + column as usize]
                            .clamp(0.0, 1.0),
                    )
                } else {
                    if invert_selection {
                        1.0
                    } else {
                        0.0
                    }
                }
            } else {
                1.0
            };
            if inside <= 0.0 {
                if rgba[index] != 0
                    || rgba[index + 1] != 0
                    || rgba[index + 2] != 0
                    || rgba[index + 3] != 0
                {
                    dropped += 1;
                }
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = 0;
            } else if inside < 1.0 {
                rgba[index + 3] = (f64::from(rgba[index + 3]) * inside)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
        eprintln!("  选区 {name} 裁剪：清掉 {dropped} 个选区外像素 ✓");
        clipped_away += dropped;
        let kept = painted.saturating_sub(dropped) as f64;
        let total = painted.max(1) as f64;
        clip_coverage = Some(kept / total);
    }
    let (mut rgba, mut x0, mut y0, mut width, mut height) = (rgba, x0, y0, width, height);
    if seg_symmetry != yanshi_render::Symmetry::None {
        let (doc_w, doc_h) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| {
                (
                    document.state().width as i64,
                    document.state().height as i64,
                )
            })
            .unwrap_or((0, 0));
        if doc_w > 0 && doc_h > 0 {
            let (x0i, y0i) = (x0 as i64, y0 as i64);
            let (wi, hi) = (width as i64, height as i64);
            let (mirror_x0, mirror_y0) = match seg_symmetry {
                yanshi_render::Symmetry::Vertical => (doc_w - (x0i + wi), y0i),
                yanshi_render::Symmetry::Horizontal => (x0i, doc_h - (y0i + hi)),
                yanshi_render::Symmetry::None => (x0i, y0i),
            };
            let nx0 = x0i.min(mirror_x0);
            let ny0 = y0i.min(mirror_y0);
            let nx1 = (x0i + wi).max(mirror_x0 + wi);
            let ny1 = (y0i + hi).max(mirror_y0 + hi);
            let nw = usize::try_from((nx1 - nx0).max(0)).unwrap_or(0);
            let nh = usize::try_from((ny1 - ny0).max(0)).unwrap_or(0);
            if nw > 0 && nh > 0 {
                let mut merged = vec![0u8; nw * nh * 4];
                let mut paste =
                    |src: &[u8], sw: usize, sh: usize, at_x: i64, at_y: i64, flip: bool| {
                        for row in 0..sh {
                            for col in 0..sw {
                                let src_col = if flip { sw - 1 - col } else { col };
                                let si = (row * sw + src_col) * 4;
                                if si + 3 >= src.len() {
                                    continue;
                                }
                                let a = src[si + 3];
                                if a == 0 {
                                    continue;
                                }
                                let dx = at_x - nx0 + col as i64;
                                let dy = at_y - ny0 + row as i64;
                                if dx < 0 || dy < 0 || dx >= nw as i64 || dy >= nh as i64 {
                                    continue;
                                }
                                let di = (dy as usize * nw + dx as usize) * 4;
                                if a >= merged[di + 3] {
                                    merged[di..di + 4].copy_from_slice(&src[si..si + 4]);
                                }
                            }
                        }
                    };
                let vertical = seg_symmetry == yanshi_render::Symmetry::Vertical;
                paste(&rgba, width, height, x0i, y0i, false);
                paste(&rgba, width, height, mirror_x0, mirror_y0, vertical);
                rgba = merged;
                x0 = i32::try_from(nx0).unwrap_or(0);
                y0 = i32::try_from(ny0).unwrap_or(0);
                width = nw;
                height = nh;
            }
        }
    }
    // Feat-4a: 原生锁定透明像素（Alpha Lock）—— 仅在图层已有不透明像素处落墨，不向透明区扩张
    let (layer_alpha_lock, doc_w_i32, doc_h_i32) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|doc| {
            let st = doc.state();
            let locked = st
                .layers
                .get(&layer_id)
                .map(|layer| layer.alpha_lock)
                .unwrap_or(false);
            (locked, st.width as i32, st.height as i32)
        })
        .unwrap_or((false, 0, 0));
    if layer_alpha_lock && width > 0 && height > 0 && doc_w_i32 > 0 && doc_h_i32 > 0 {
        let cx0 = x0.max(0);
        let cy0 = y0.max(0);
        let cx1 = (x0 + width as i32).min(doc_w_i32);
        let cy1 = (y0 + height as i32).min(doc_h_i32);
        if cx1 > cx0 && cy1 > cy0 {
            let lock_bbox = yanshi_core::Bbox::new(
                f64::from(cx0),
                f64::from(cy0),
                f64::from(cx1 - cx0),
                f64::from(cy1 - cy0),
            );
            if let Ok((lw, lh, layer_rgba)) =
                ctx.workspace
                    .render_region_layer_rgba(&ctx.doc_id, lock_bbox, &layer_id)
            {
                let (lw_usize, lh_usize) = (lw as usize, lh as usize);
                for sy in 0..height {
                    let doc_y = y0 + sy as i32;
                    for sx in 0..width {
                        let doc_x = x0 + sx as i32;
                        let dst_i = (sy * width + sx) * 4;
                        let dst_a = if doc_x >= cx0 && doc_y >= cy0 {
                            let lx = (doc_x - cx0) as usize;
                            let ly = (doc_y - cy0) as usize;
                            if lx < lw_usize && ly < lh_usize {
                                layer_rgba
                                    .get((ly * lw_usize + lx) * 4 + 3)
                                    .copied()
                                    .unwrap_or(0)
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        if dst_a == 0 {
                            rgba[dst_i] = 0;
                            rgba[dst_i + 1] = 0;
                            rgba[dst_i + 2] = 0;
                            rgba[dst_i + 3] = 0;
                        } else if dst_a < 255 && rgba[dst_i + 3] > 0 {
                            rgba[dst_i + 3] =
                                ((u16::from(rgba[dst_i + 3]) * u16::from(dst_a) + 127) / 255) as u8;
                        }
                    }
                }
            }
        } else {
            rgba.fill(0);
        }
    }

    // Feat-4b / BUG-02: 原生留白液（Protect Highlights / Masking Fluid）
    // 默认 scope="painted_only" 仅保护目标图层已绘制像素（layer_alpha > 0.05）的高光，避免误伤空白浅色纸底；
    // 显式传 protect_highlights_scope="composite" 时按整幅合成画布亮度保护（含纸底）。
    let protect_highlights_threshold = args
        .get("protect_highlights")
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_bool().map(|b| if b { 0.88 } else { 0.0 }))
        })
        .unwrap_or(0.0);
    let protect_highlights_scope = match optional_str(args, "protect_highlights_scope") {
        Some(scope) => {
            if !matches!(scope.as_str(), "painted_only" | "composite") {
                crate::tools::bail_invalid!(
                    "未知 protect_highlights_scope「{scope}」⇒ 可用：painted_only（缺省，仅保护目标图层已绘制高光）/ composite（按整幅合成画布含纸底保护）"
                );
            }
            scope
        }
        None => "painted_only".to_owned(),
    };
    if protect_highlights_threshold > 0.0
        && width > 0
        && height > 0
        && doc_w_i32 > 0
        && doc_h_i32 > 0
    {
        let threshold = protect_highlights_threshold.clamp(0.05, 1.0);
        let feather = 0.06_f64;
        let painted_only = protect_highlights_scope == "painted_only";
        let cx0 = x0.max(0);
        let cy0 = y0.max(0);
        let cx1 = (x0 + width as i32).min(doc_w_i32);
        let cy1 = (y0 + height as i32).min(doc_h_i32);
        if cx1 > cx0 && cy1 > cy0 {
            let mask_bbox = yanshi_core::Bbox::new(
                f64::from(cx0),
                f64::from(cy0),
                f64::from(cx1 - cx0),
                f64::from(cy1 - cy0),
            );
            let sample_res = if painted_only {
                ctx.workspace
                    .render_region_layer_rgba(&ctx.doc_id, mask_bbox, &layer_id)
            } else {
                ctx.workspace.render_region_raw(&ctx.doc_id, mask_bbox)
            };
            if let Ok((mw, mh, canvas_rgba)) = sample_res {
                let (mw_usize, mh_usize) = (mw as usize, mh as usize);
                for sy in 0..height {
                    let doc_y = y0 + sy as i32;
                    if doc_y < cy0 {
                        continue;
                    }
                    let my = (doc_y - cy0) as usize;
                    if my >= mh_usize {
                        continue;
                    }
                    for sx in 0..width {
                        let dst_i = (sy * width + sx) * 4;
                        if rgba[dst_i + 3] == 0 {
                            continue;
                        }
                        let doc_x = x0 + sx as i32;
                        if doc_x < cx0 {
                            continue;
                        }
                        let mx = (doc_x - cx0) as usize;
                        if mx >= mw_usize {
                            continue;
                        }
                        let bg_i = (my * mw_usize + mx) * 4;
                        if bg_i + 3 >= canvas_rgba.len() {
                            continue;
                        }
                        if painted_only && canvas_rgba[bg_i + 3] <= 13 {
                            // layer_alpha <= 0.05 => unpainted blank paper; allow paint to land
                            continue;
                        }
                        let lum = (0.2126 * f64::from(canvas_rgba[bg_i])
                            + 0.7152 * f64::from(canvas_rgba[bg_i + 1])
                            + 0.0722 * f64::from(canvas_rgba[bg_i + 2]))
                            / 255.0;
                        if lum >= threshold {
                            rgba[dst_i] = 0;
                            rgba[dst_i + 1] = 0;
                            rgba[dst_i + 2] = 0;
                            rgba[dst_i + 3] = 0;
                        } else if lum > threshold - feather {
                            let t = ((lum - (threshold - feather)) / feather).clamp(0.0, 1.0);
                            let smooth = t * t * (3.0 - 2.0 * t);
                            let keep = 1.0 - smooth;
                            rgba[dst_i + 3] = (f64::from(rgba[dst_i + 3]) * keep)
                                .round()
                                .clamp(0.0, 255.0)
                                as u8;
                            if rgba[dst_i + 3] == 0 {
                                rgba[dst_i] = 0;
                                rgba[dst_i + 1] = 0;
                                rgba[dst_i + 2] = 0;
                            }
                        }
                    }
                }
            }
        }
    }

    let ink_seed = args.get("seed").and_then(Value::as_u64).unwrap_or(0);
    let est_radius_px = args
        .get("size")
        .and_then(Value::as_f64)
        .map(|s| (s * 0.5).max(2.0))
        .unwrap_or(12.0);

    // P0-1 / P0-2 / P0-4 融合单趟并行：单笔双色蘸墨 + 侧锋水滴足迹 + 多股笔毛开叉飞白
    // 每像素仅做 1 次最近路径站查询，且大包围盒自动多线程并行；开叉启用时接管枯笔断裂避免双重发灰
    let dip_depletion = resolve_ink_dip_depletion(&ctx.doc_id, &layer_id, args)?;
    let depletion = args
        .get("depletion")
        .and_then(Value::as_f64)
        .or(dip_depletion)
        .or_else(|| ink_tone_resolved.as_ref().map(|(_, _, dep)| *dep))
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let long_dry = ink_load_cfg
        .as_ref()
        .map(|c| c.longitudinal_dry_shift)
        .unwrap_or(0.0);
    let bristle_cfg = parse_bristle_split_config(args, &name, depletion, long_dry)?;
    let stroke_ink_rgb = effective_color
        .and_then(|c| brush_color_to_srgb_bytes_with_space(c, seg_color_space).ok())
        .unwrap_or([14, 13, 12]);
    let stroke_target_opacity = effective_opacity.unwrap_or(0.95).clamp(0.05, 1.0);
    if !is_erase && corner_pivot_flare > 0.005 && seg_points.len() >= 3 && width > 0 && height > 0 {
        let est_r = explicit_width_range
            .map(|(_, w_max)| (w_max * 0.5).max(1.5))
            .unwrap_or(est_radius_px);
        apply_corner_pivot_flare_rgba(
            &mut rgba,
            x0,
            y0,
            width,
            height,
            seg_points,
            seg_widths,
            est_r,
            corner_pivot_flare,
            stroke_ink_rgb,
            stroke_target_opacity,
            ink_seed,
        );
    }
    if !is_erase && width > 0 && height > 0 {
        let est_r = explicit_width_range
            .map(|(_, w_max)| (w_max * 0.5).max(1.5))
            .unwrap_or(est_radius_px);
        apply_chinese_ink_fused_rgba(
            &mut rgba,
            x0,
            y0,
            width,
            height,
            seg_points,
            seg_tilts,
            seg_widths,
            seg_sensors,
            est_r,
            depletion.max(long_dry * 0.8),
            ink_load_cfg.as_ref(),
            bristle_cfg.as_ref(),
            dab_profile,
            ink_seed,
        );
    }
    let min_dab_flag = optional_bool(args, "min_dab_guarantee").unwrap_or(false);
    let hairline_w_max = explicit_width_range
        .map(|(_, w_max)| w_max)
        .or_else(|| args.get("size").and_then(Value::as_f64))
        .unwrap_or(999.0);
    let hairline_w_min = explicit_width_range
        .map(|(w_min, _)| w_min)
        .unwrap_or(hairline_w_max);
    let hairline_protected = !is_erase
        && min_dab_flag
        && hairline_w_min <= 2.5
        && seg_points.len() >= 2
        && width > 0
        && height > 0;
    if hairline_protected {
        let _ = reinforce_hairline_aa_rgba(
            &mut rgba,
            x0,
            y0,
            width,
            height,
            seg_points,
            seg_widths,
            hairline_w_max.min(2.5),
            stroke_ink_rgb,
            stroke_target_opacity,
            depletion,
        );
    } else if bristle_cfg.is_none()
        && depletion > 0.0
        && seg_points.len() >= 2
        && width > 0
        && height > 0
    {
        apply_stroke_depletion_rgba(
            &mut rgba, x0, y0, width, height, seg_points, depletion, ink_seed,
        );
    }

    // GAP-05: canvas_tooth_map — 纸纹/布纹高度图参与像素沉积调制
    if let Some(tooth_cfg) = parse_canvas_tooth_config(args.get("canvas_tooth_map"))? {
        if width > 0 && height > 0 && tooth_cfg.strength > 0.0 {
            apply_canvas_tooth_rgba(&mut rgba, x0, y0, width, height, &tooth_cfg);
        }
    }

    // 沉墨颗粒感（松烟 / 油烟 / 矿物石色）
    let ink_type_str = optional_str(args, "ink_type");
    if !is_erase
        && width > 0
        && height > 0
        && (ink_type_str.is_some() || chinese_pigment_granulation >= 0.12)
    {
        apply_ink_granulation_rgba(
            &mut rgba,
            x0,
            y0,
            width,
            height,
            ink_type_str.as_deref(),
            chinese_pigment_granulation,
            ink_seed,
        )?;
    }

    // P0-3 + 跨笔湿破湿 / 撞水 / 撞粉 / 清水推染笔
    let water_brush = optional_bool(args, "water_brush").unwrap_or(false);
    let pigment_mix_flag = args
        .get("color_mixing")
        .and_then(Value::as_str)
        .is_some_and(|m| m.eq_ignore_ascii_case("pigment"));
    if optional_bool(args, "dry_wetness").unwrap_or(false) {
        clear_layer_wetness(&ctx.doc_id, &layer_id);
    }
    let mut touched_wetness = false;
    if let Some(ref wet_cfg) = wet_ink_cfg {
        if !is_erase && width >= 3 && height >= 3 {
            let (doc_w, doc_h) = ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|doc| (doc.state().width, doc.state().height))
                .unwrap_or((0, 0));
            let needs_under_blend = water_brush
                || matches!(
                    wet_cfg.po_mo,
                    PoMoMode::ShuiPoMo
                        | PoMoMode::DanPoNong
                        | PoMoMode::ZhuangShui
                        | PoMoMode::ZhuangFen
                );
            if needs_under_blend && doc_w > 0 && doc_h > 0 {
                let sample_box = yanshi_core::Bbox::new(
                    f64::from(x0),
                    f64::from(y0),
                    width as f64,
                    height as f64,
                );
                if let Ok((uw, uh, under_rgba)) =
                    ctx.workspace
                        .render_region_layer_rgba(&ctx.doc_id, sample_box, &layer_id)
                {
                    if uw as usize == width && uh as usize == height {
                        let wet_patch =
                            sample_wetness_patch(&ctx.doc_id, &layer_id, x0, y0, width, height);
                        let _ = blend_wet_on_wet_with_under_layer(
                            &mut rgba,
                            &under_rgba,
                            &wet_patch,
                            x0,
                            y0,
                            width,
                            height,
                            wet_cfg.po_mo,
                            water_brush,
                            wet_cfg.water,
                            pigment_mix_flag,
                            ink_seed,
                        );
                    }
                }
            }
            let _ = apply_wet_ink_diffusion_rgba(
                &ctx.doc_id,
                &layer_id,
                doc_w,
                doc_h,
                &mut rgba,
                x0,
                y0,
                width,
                height,
                wet_cfg,
                ink_seed,
            );
            touched_wetness = true;
        }
    } else if water_brush && !is_erase && width >= 3 && height >= 3 {
        let sample_box =
            yanshi_core::Bbox::new(f64::from(x0), f64::from(y0), width as f64, height as f64);
        if let Ok((uw, uh, under_rgba)) =
            ctx.workspace
                .render_region_layer_rgba(&ctx.doc_id, sample_box, &layer_id)
        {
            if uw as usize == width && uh as usize == height {
                let wet_patch = sample_wetness_patch(&ctx.doc_id, &layer_id, x0, y0, width, height);
                let _ = blend_wet_on_wet_with_under_layer(
                    &mut rgba,
                    &under_rgba,
                    &wet_patch,
                    x0,
                    y0,
                    width,
                    height,
                    PoMoMode::ShuiPoMo,
                    true,
                    0.82,
                    pigment_mix_flag,
                    ink_seed,
                );
            }
        }
    }

    // 落盘 CAS 前仅对启用水墨扩散/外扩边距的笔触紧裁四周全透明边距，常规笔触与 replay_brush_bitmap 保持逐字节一致
    let has_ink_post = extra_pad_px > 0.0
        || wet_ink_cfg.is_some()
        || ink_load_cfg.is_some()
        || bristle_cfg.is_some()
        || dab_profile != DabProfile::Round;
    if !is_erase && has_ink_post && width > 0 && height > 0 {
        let (cropped_rgba, cx0, cy0, cw, ch) = tight_crop_rgba_region(rgba, x0, y0, width, height);
        rgba = cropped_rgba;
        x0 = cx0;
        y0 = cy0;
        width = cw;
        height = ch;
    }

    let composite = ctx.workspace.store().put(&rgba)?;
    ctx.time(Phase::Raster, composite_started);
    let mut import_args = json!({
        "source": {
            "kind": "brush",
            "brush": name,
            "brush_params": seg_brush_params.cloned().unwrap_or(Value::Null),
            "points": seg_points_source,
            "times": seg_times_source,
            "size": size_source,
            "color": color_source,
            "color_to": color_to_source,
            "color_space": args.get("color_space").cloned().unwrap_or(Value::Null),
            "color_mixing": args.get("color_mixing").cloned().unwrap_or(Value::Null),
            "smooth": smooth_source,
            "opacity": opacity_source,
            "hardness": hardness_source,
            "seed": args.get("seed").and_then(serde_json::Value::as_u64).unwrap_or(0),
            "symmetry": symmetry_name,
            "sensors": sensors_source,
        },
        "layer_id": layer_id,
        "object_id": if seg_force_fresh_object {
            None
        } else {
            optional_str(args, "object_id")
        },
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": x0, "y": y0, "w": width, "h": height},
    });
    if is_erase {
        import_args["blend"] = json!("erase");
    } else if ink_blend_mode == InkBlendMode::InkMultiply {
        import_args["blend"] = json!("ink_multiply");
    } else if ink_blend_mode == InkBlendMode::InkWetMerge {
        import_args["blend"] = json!("ink_wet_merge");
    }
    let value = write_import_image(ctx, &import_args)?;
    if let Some(seq) = value.get("seq").and_then(Value::as_u64) {
        if touched_wetness {
            record_wetness_snapshot_for_seq(&ctx.doc_id, &layer_id, seq);
        }
        stamp_ink_dip_seq(&ctx.doc_id, &layer_id, seq);
    }

    let (ink_footprint_pixels, ink_mass) =
        rgba.chunks_exact(4)
            .fold((0usize, 0u64), |(footprint, mass), px| {
                if px[3] != 0 {
                    (footprint + 1, mass + u64::from(px[3]))
                } else {
                    (footprint, mass)
                }
            });
    Ok(BrushSegmentPainted {
        value,
        brush: name,
        steps,
        painted,
        dropped: clipped_away,
        clip_coverage,
        ink_footprint_pixels,
        ink_mass,
        max_delta,
        delta_distribution,
        fed_base,
        short_stroke_hint,
        brush_params_report,
        region_x: x0,
        region_y: y0,
        region_w: width,
        region_h: height,
    })
}

struct BrushSegmentPainted {
    /// `write_import_image` 的回执（含该段提交的 `atom_id`／`seq`／`dirty_bbox`／`preview`）。
    value: Value,
    /// 笔刷名（`paint_brush` 回的解析后资产名）。
    brush: String,
    /// 引擎步数。
    steps: usize,
    /// 裁剪前铺开面积。
    painted: usize,
    /// 选区裁掉的落墨像素数（该段）。
    dropped: usize,
    /// 选区内覆盖率（该段；未裁剪时 `None`）。
    clip_coverage: Option<f64>,
    /// 足迹像素数（裁剪后缓冲的 alpha 非零数）。
    ink_footprint_pixels: usize,
    /// 墨量（`Σalpha`）。
    ink_mass: u64,
    /// 最大通道改变量。
    max_delta: u8,
    /// 差值分布。
    delta_distribution: DeltaDistribution,
    /// 是否吃了底图。
    fed_base: bool,
    /// 短笔触兜底提示（反馈期 1：路径撑不满 dab 间距时延长落一枚 dab 的诊断事实；无兜底时 `None`）。
    short_stroke_hint: Option<String>,
    /// `brush_params` 覆盖诊断报告。
    brush_params_report: Option<Value>,
    /// 该段提交区域（文档坐标）。
    region_x: i32,
    region_y: i32,
    region_w: usize,
    region_h: usize,
}

struct SmudgeSplitDecision {
    /// 沿用的调用方 `group_id`，或服务端生成的 `split_<ulid>`。
    group_id: String,
    /// 按弧长均分的段点列（相邻段共享接点）。
    segments: Vec<Vec<(f64, f64, f64)>>,
    /// 与段点列对齐的段时间（长度不对齐时为空 ⇒ 距离步进老行为）。
    segment_dtimes: Vec<Vec<f64>>,
    /// 每段预测成本（毫秒，皆 ≤ 预算）。
    segment_costs_ms: Vec<f64>,
    /// 每段弧长（px）。
    segment_path_lengths_px: Vec<f64>,
    /// 可达量（px，≤ 期 2 上限）。
    reach_px: f64,
}

fn decide_smudge_split(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    points: &[(f64, f64, f64)],
    dtimes: &[f64],
    merged_brush_params: &Option<Value>,
    sensors: BrushSensors,
    size: Option<f64>,
) -> Option<SmudgeSplitDecision> {
    let brush_name = require_str(args, "brush").ok()?;
    let (loaded_name, mut brush) = load_brush(ctx.workspace, &brush_name).ok()?;
    brush.viewzoom = sensors.viewzoom;
    brush.barrel_rotation = sensors.barrel_rotation_deg;
    if let Some(diameter) = size {
        if diameter <= 0.0 {
            return None;
        }
        let log_r = libm::log(diameter / 2.0) as f32;
        if loaded_name.starts_with("maobi-") {
            let mut radius_setting = brush.get(hokusai::BrushSetting::Radius).clone();
            radius_setting.base_value = log_r;
            brush.set(hokusai::BrushSetting::Radius, radius_setting);
        } else {
            brush.set(
                hokusai::BrushSetting::Radius,
                hokusai::SettingValue::constant(log_r),
            );
        }
    }
    if let Some(params) = merged_brush_params {
        apply_brush_params(&mut brush, params).ok()?;
    }
    check_smudge_budget(&brush, points, size).err()?;
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let reach_px = smudge_reach_px(&brush)?;
    if reach_px > yanshi_render::MAX_EFFECT_PADDING as f64 {
        return None;
    }
    let path_len = brush_points_path_len_px(points);
    let plan = smudge_split_plan(path_len, radius_px)?;
    let segments = split_points_by_arclength(points, plan.segments);
    if segments.len() != plan.segments {
        return None;
    }
    let mut segment_costs_ms = Vec::with_capacity(segments.len());
    let mut segment_path_lengths_px = Vec::with_capacity(segments.len());
    for seg in &segments {
        let seg_len = brush_points_path_len_px(seg);
        let seg_cost = smudge_stroke_cost_ms(seg_len, radius_px);
        if seg_cost > SMUDGE_BUDGET_MS {
            return None;
        }
        segment_path_lengths_px.push(seg_len);
        segment_costs_ms.push(seg_cost);
    }
    let segment_dtimes = split_dtimes_by_arclength(points, dtimes, plan.segments)
        .unwrap_or_else(|| vec![Vec::new(); plan.segments]);
    let group_id = optional_str(args, "group_id")
        .unwrap_or_else(|| format!("split_{}", yanshi_core::Ulid::new().encode()));
    Some(SmudgeSplitDecision {
        group_id,
        segments,
        segment_dtimes,
        segment_costs_ms,
        segment_path_lengths_px,
        reach_px,
    })
}

pub(super) fn write_brush_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if let Some(v4_res) = try_execute_v4_physics_stroke(ctx, args) {
        return v4_res;
    }
    let anchor_mode = optional_str(args, "anchor_mode").unwrap_or_else(|| "data".to_owned());
    if anchor_mode != "data" {
        crate::tools::bail_invalid!("anchor_mode 只支持 data（缺省）—— {anchor_mode} 还没实现：dual（两张图：干净 ＋ 带 Overlay）需要额外的缩略图合成通道，已记录在需求文档 P1 #12" );
    }
    ctx.pending_label = optional_str(args, "label");
    ctx.pending_group_id = optional_str(args, "group_id");
    if let Some(wait) = args.get("wait_for_render").and_then(Value::as_bool) {
        ctx.set_wait_for_render(wait);
    }

    if !optional_bool(args, "preview").unwrap_or(true) {
        ctx.preview = false;
    }

    require_str(args, "layer_id").map_err(|error| missing_layer_id_with_layers(ctx, error))?;
    let brush_name = require_str(args, "brush")?;
    let points = parse_brush_points(args)?;
    let points = expand_degenerate_points(points, args.get("size").and_then(Value::as_f64));
    let dtimes = parse_brush_point_times(args)?;
    let sensors = match args.get("sensors") {
        Some(value) if !value.is_null() => brush_sensors_from_value(value)?,
        _ => BrushSensors::default(),
    };
    let mut tilts = parse_brush_point_tilts(args, sensors)?;
    let mut points = apply_brush_style(points, args)?;
    let mut widths = parse_brush_point_widths(args, points.len())?;
    if let Some(cal_mode) = optional_str(args, "calligraphy") {
        apply_calligraphy_dynamics(&mut points, &mut tilts, &cal_mode)?;
        apply_curvature_turn_dynamics(&mut points);
    } else if optional_bool(args, "turn_accent").unwrap_or(false) {
        apply_curvature_turn_dynamics(&mut points);
    }
    // P1-2：中锋细线宣纸阻力“涩笔微颤”（对 maobi-langhao/gouxian/shufa/jianhao 联动 hand_tremor）
    if let Some(ht) = args
        .get("hand_tremor")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.005)
    {
        let bn = brush_name.to_ascii_lowercase();
        if bn.contains("maobi-langhao")
            || bn.contains("maobi-gouxian")
            || bn.contains("maobi-shufa")
            || bn.contains("maobi-jianhao")
        {
            let seed = args
                .get("tremor_seed")
                .or_else(|| args.get("seed"))
                .and_then(Value::as_u64)
                .unwrap_or(17);
            apply_paper_resistance_tremor(&mut points, &mut tilts, &mut widths, ht, seed);
        }
    }
    let points: Vec<(f64, f64, f64)> = if args.get("path_guide").is_some() {
        let coords: Vec<(f64, f64)> = points.iter().map(|p| (p.0, p.1)).collect();
        let snapped = apply_path_guide_xy(ctx, args, coords)?;
        points
            .into_iter()
            .zip(snapped)
            .map(|((_, _, pressure), (x, y))| (x, y, pressure))
            .collect()
    } else {
        points
    };
    let symmetry = parse_symmetry_arg(args)?;
    let points_source = json!(points
        .iter()
        .map(|(x, y, pressure)| json!([x, y, pressure]))
        .collect::<Vec<_>>());
    let times_source = args
        .get("points")
        .and_then(Value::as_array)
        .map(|items| {
            Value::Array(
                items
                    .iter()
                    .map(|item| {
                        item.as_array()
                            .and_then(|pair| pair.get(3))
                            .cloned()
                            .unwrap_or(Value::Null)
                    })
                    .collect(),
            )
        })
        .unwrap_or(Value::Null);
    let color_source = args.get("color").cloned().unwrap_or(Value::Null);
    let color_to_source = args.get("color_to").cloned().unwrap_or(Value::Null);
    if let Some(raw) = args.get("opacity").and_then(Value::as_f64) {
        if !(0.0..=1.0).contains(&raw) {
            crate::tools::bail_invalid!(
                "opacity 必须在 0..1（给了 {raw}）⇒ 越界不再静默夹紧；0 = 全透明，1 = 全不透明"
            );
        }
    }
    let (doc_width, doc_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            (
                document.state().width as i32,
                document.state().height as i32,
            )
        })
        .unwrap_or((0, 0));
    let (x0, y0, x1, y1, _, _) =
        brush_stroke_region(&points, args.get("size").and_then(Value::as_f64));
    let entirely_outside = x1 <= 0 || y1 <= 0 || x0 >= doc_width || y0 >= doc_height;
    let clipped = x0 < 0 || y0 < 0 || x1 > doc_width || y1 > doc_height;
    if entirely_outside {
        crate::tools::bail_invalid!("整条笔迹都在画布**外面** ⇒ 一枚 dab 都不会落上 ✓。画布是 {doc_width}×{doc_height} （原点在**左上角** ✓，坐标就是**文档像素** ✓），而这条笔迹的范围是 x {x0}..{x1}、y {y0}..{y1}（含笔尖半径）⇒ 把坐标挪进画布内即可 ✓ —— 这不是笔刷的问题 ✗，**别去换笔刷** ✓" );
    }
    let points = if optional_bool(args, "smooth").unwrap_or(false) {
        smooth_stroke_points(&points)
    } else {
        points
    };
    let points = match args.get("dwell").and_then(Value::as_f64) {
        Some(strength) => apply_curvature_dwell(&points, strength),
        None => points,
    };
    let points = match args.get("tremor").and_then(Value::as_f64) {
        Some(amount) => {
            let seed = args.get("tremor_seed").and_then(Value::as_u64).unwrap_or(0);
            apply_tremor(&points, amount, seed)
        }
        None => points,
    };
    let mut points = points;
    let pressure_curve = optional_str(args, "pressure_curve").unwrap_or_else(|| "flat".to_owned());
    let envelope_wanted = if !all_points_have_pressure(args) {
        true
    } else {
        matches!(pressure_curve.as_str(), "auto") && points_are_flat(&points)
    };
    let envelope_warning: Option<String> = {
        let auto_explicit = args.get("pressure_curve").and_then(Value::as_str) == Some("auto");
        let humanize_explicit = optional_bool(args, "humanize") == Some(true);
        let has_pressure = all_points_have_pressure(args);
        let flat = points_are_flat(&points);
        let envelope_applied = optional_bool(args, "humanize").unwrap_or(true) && envelope_wanted;
        if auto_explicit && has_pressure && !flat {
            Some(if humanize_explicit {
                "`pressure_curve:auto` 不生效：点里压力已有起伏，包络只在恒定压力时补；`humanize:true` 也因此不生效".to_owned()
            } else {
                "`pressure_curve:auto` 不生效：点里压力已有起伏，包络只在恒定压力时补".to_owned()
            })
        } else if humanize_explicit && has_pressure && !envelope_applied {
            Some(if flat {
                "`humanize:true` 不生效：点里压力恒定但 `pressure_curve` 不是 `auto`（缺省 `flat`），包络只在恒定压力 + `auto` 时补".to_owned()
            } else {
                "`humanize:true` 不生效：点里压力已有起伏，包络只在恒定压力 + `pressure_curve:auto` 时补".to_owned()
            })
        } else {
            None
        }
    };
    if optional_bool(args, "humanize").unwrap_or(true) && envelope_wanted {
        apply_humanize_envelope(&mut points);
    }
    let color_mixing = match optional_str(args, "color_mixing") {
        Some(name) => yanshi_render::color::ColorMixing::parse(&name).ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, format!("未知 color_mixing {name} ⇒ 可用：rgb（缺省）/ linear（物理正确混色）/ pigment（光谱颜料）" ))
        })?,
        None => yanshi_render::color::ColorMixing::Rgb,
    };
    let (points, glaze_passes) = if optional_bool(args, "glaze").unwrap_or(false) {
        let passes = args
            .get("glaze_passes")
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .clamp(1, 8) as usize;
        let size = args
            .get("size")
            .and_then(Value::as_f64)
            .unwrap_or(24.0)
            .max(1.0);
        (apply_glaze_passes(&points, passes, size * 0.18), passes)
    } else {
        (points, 1usize)
    };
    let glaze_opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .map(|value| value / glaze_passes as f64);
    let merged_brush_params = {
        let mut merged = merge_intent_brush_params(args)?;
        if let Some(mode) = optional_str(args, "override_mode") {
            if !matches!(mode.as_str(), "base" | "force" | "replace") {
                crate::tools::bail_invalid!(
                    "未知 override_mode「{mode}」⇒ 可用：base（缺省，仅改 base_value）/ force（清除 .myb 内部输入曲线强制固定）"
                );
            }
            if let Some(Value::Object(ref mut map)) = merged {
                map.entry("_override_mode".to_owned())
                    .or_insert_with(|| json!(mode));
            }
        }
        if optional_bool(args, "min_dab_guarantee").unwrap_or(false) {
            let map = merged.get_or_insert_with(|| json!({}));
            if let Some(obj) = map.as_object_mut() {
                obj.insert("_min_dab_guarantee".to_owned(), json!(1.0));
            }
        }
        merged
    };

    let color_space = parse_color_space_arg(args)?;
    let (
        mut value,
        name,
        steps,
        painted,
        clipped_away,
        clip_coverage,
        ink_footprint_pixels,
        ink_mass,
        max_delta,
        delta_distribution,
        fed_base,
        x0,
        y0,
        width,
        height,
        short_stroke_hint,
        brush_params_report,
    ) = if let Some(plan) = decide_smudge_split(
        ctx,
        args,
        &points,
        &dtimes,
        &merged_brush_params,
        sensors,
        args.get("size").and_then(Value::as_f64),
    ) {
        let mut seg_values: Vec<BrushSegmentPainted> = Vec::with_capacity(plan.segments.len());
        let mut committed = 0usize;
        let mut failed: Option<YanshiError> = None;
        for (index, seg_points) in plan.segments.iter().enumerate() {
            let seg_points_source = json!(seg_points
                .iter()
                .map(|(x, y, pressure)| json!([x, y, pressure]))
                .collect::<Vec<_>>());
            let seg_tilts_owned = tilts
                .as_deref()
                .map(|t| resample_tilts_to_len(t, seg_points.len()));
            let seg_widths_owned = widths
                .as_deref()
                .map(|w| resample_widths_to_len(w, seg_points.len()));
            let seg = paint_and_commit_brush_segment(
                ctx,
                args,
                seg_points,
                seg_tilts_owned.as_deref(),
                seg_widths_owned.as_deref(),
                &plan.segment_dtimes[index],
                &seg_points_source,
                &Value::Null,
                false,
                glaze_opacity,
                merged_brush_params.as_ref(),
                color_mixing,
                sensors,
                color_space,
                symmetry,
                Some(&plan.group_id),
                true,
            );
            match seg {
                Ok(seg) => {
                    committed += 1;
                    seg_values.push(seg);
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }
        if let Some(error) = failed {
            ctx.pending_group_id = None;
            ctx.pending_label = None;
            let rolled_back = write_revert_group(ctx, &json!({"group_id": plan.group_id}))
                .ok()
                .and_then(|v| v["reverted_count"].as_u64())
                .unwrap_or(0);
            let message = format!("{error}");
            return Err(YanshiError::new(
                error.code,
                ErrorContext::detail(format!(
                    "涂抹拆分落笔第 {} 段失败（已提交 {committed} 段，已同组 revert {rolled_back} 段，不留半截笔画）⇒ 原错：{message}",
                    committed + 1
                )),
            ));
        }
        let total_painted: usize = seg_values.iter().map(|s| s.painted).sum();
        let total_dropped: usize = seg_values.iter().map(|s| s.dropped).sum();
        let any_clipped = seg_values.iter().any(|s| s.clip_coverage.is_some());
        let merged_coverage = if any_clipped {
            Some(
                (total_painted.saturating_sub(total_dropped) as f64)
                    / (total_painted.max(1) as f64),
            )
        } else {
            None
        };
        let (ux0, uy0, ux1, uy1) = seg_values.iter().fold(
            (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
            |(ax0, ay0, ax1, ay1), s| {
                (
                    ax0.min(s.region_x),
                    ay0.min(s.region_y),
                    ax1.max(s.region_x + s.region_w as i32),
                    ay1.max(s.region_y + s.region_h as i32),
                )
            },
        );
        let mut value = seg_values
            .last()
            .expect("拆分至少两段，末段必在")
            .value
            .clone();
        value["dirty_bbox"] = json!([ux0, uy0, ux1 - ux0, uy1 - uy0]);
        value["split"] = json!(true);
        value["split_segments"] = json!(plan.segments.len());
        value["split_group_id"] = json!(plan.group_id);
        value["segment_costs_ms"] = json!(plan.segment_costs_ms);
        value["segment_path_lengths_px"] = json!(plan.segment_path_lengths_px);
        value["segment_atom_ids"] = json!(seg_values
            .iter()
            .map(|s| s.value["atom_id"].clone())
            .collect::<Vec<_>>());
        value["reach_cap_px"] = json!(yanshi_render::MAX_EFFECT_PADDING);
        value["reach_px"] = json!(plan.reach_px);
        value["undo_note"] = json!(format!(
            "本次落笔已拆成 {} 段、同属一组 {}：整组撤销请调 revert_group（素 undo_last 只撤最后一段，不是整组撤销）",
            plan.segments.len(),
            plan.group_id
        ));
        let all = &seg_values;
        let steps = all.iter().map(|s| s.steps).sum();
        let painted = all.iter().map(|s| s.painted).sum();
        let ink_footprint_pixels = all.iter().map(|s| s.ink_footprint_pixels).sum();
        let ink_mass = all.iter().map(|s| s.ink_mass).sum();
        let max_delta = all.iter().map(|s| s.max_delta).max().unwrap_or(0);
        let delta_distribution = DeltaDistribution {
            median: all
                .iter()
                .map(|s| s.delta_distribution.median)
                .max()
                .unwrap_or(0),
            p90: all
                .iter()
                .map(|s| s.delta_distribution.p90)
                .max()
                .unwrap_or(0),
            p99: all
                .iter()
                .map(|s| s.delta_distribution.p99)
                .max()
                .unwrap_or(0),
            changed_pixels: all
                .iter()
                .map(|s| s.delta_distribution.changed_pixels)
                .sum(),
        };
        let fed_base = all.iter().any(|s| s.fed_base);
        let name = all.last().map(|s| s.brush.clone()).unwrap_or_default();
        (
            value,
            name,
            steps,
            painted,
            total_dropped,
            merged_coverage,
            ink_footprint_pixels,
            ink_mass,
            max_delta,
            delta_distribution,
            fed_base,
            ux0,
            uy0,
            (ux1 - ux0).max(0) as usize,
            (uy1 - uy0).max(0) as usize,
            all.iter().find_map(|s| s.short_stroke_hint.clone()),
            all.iter().find_map(|s| s.brush_params_report.clone()),
        )
    } else {
        let single_tilts_owned = tilts
            .as_deref()
            .map(|t| resample_tilts_to_len(t, points.len()));
        let single_widths_owned = widths
            .as_deref()
            .map(|w| resample_widths_to_len(w, points.len()));
        let seg = paint_and_commit_brush_segment(
            ctx,
            args,
            &points,
            single_tilts_owned.as_deref(),
            single_widths_owned.as_deref(),
            &dtimes,
            &points_source,
            &times_source,
            optional_bool(args, "smooth").unwrap_or(false),
            glaze_opacity,
            merged_brush_params.as_ref(),
            color_mixing,
            sensors,
            color_space,
            symmetry,
            None,
            false,
        )?;
        (
            seg.value,
            seg.brush,
            seg.steps,
            seg.painted,
            seg.dropped,
            seg.clip_coverage,
            seg.ink_footprint_pixels,
            seg.ink_mass,
            seg.max_delta,
            seg.delta_distribution,
            seg.fed_base,
            seg.region_x,
            seg.region_y,
            seg.region_w,
            seg.region_h,
            seg.short_stroke_hint,
            seg.brush_params_report,
        )
    };
    value["brush"] = json!(name);
    value["steps"] = json!(steps);
    value["painted_pixels"] = json!(painted);
    value["painted_pixels_raw"] = json!(painted);
    value["painted_pixels_clipped"] = json!(painted.saturating_sub(clipped_away));
    value["ink_footprint_pixels"] = json!(ink_footprint_pixels);
    value["ink_mass"] = json!(ink_mass);
    value["ink_pixels"] = json!(ink_footprint_pixels);
    if let Some(coverage) = clip_coverage {
        value["clip_coverage"] = json!(coverage);
    }
    value["max_channel_delta"] = json!(max_delta);
    value["delta_median"] = json!(delta_distribution.median);
    value["delta_p90"] = json!(delta_distribution.p90);
    value["delta_p99"] = json!(delta_distribution.p99);
    value["changed_pixels"] = json!(delta_distribution.changed_pixels);
    let (landed_reason, landed) = landed_reason(
        painted.saturating_sub(clipped_away) as u64,
        ink_footprint_pixels as u64,
        u64::from(max_delta),
    );
    value["landed"] = json!(landed);
    value["landed_reason"] = json!(landed_reason);
    value["applied"] = applied_echo(ctx, args);
    let background_from_state = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            document
                .state()
                .background
                .get("r")
                .and_then(Value::as_u64)
                .is_some()
        })
        .unwrap_or(false);
    value["delta_regime"] = json!(if fed_base {
        "canvas_base"
    } else if background_from_state {
        "document_background_base"
    } else {
        "white_base"
    });
    if args.get("sensors").is_some_and(|v| !v.is_null()) {
        value["sensors_applied"] = json!({
            "xtilt": sensors.xtilt,
            "ytilt": sensors.ytilt,
            "twist_deg": sensors.barrel_rotation_deg,
            "viewzoom": sensors.viewzoom,
        });
    }
    value["render_backend"] = json!(backend_label());
    value["region"] = json!({"x": x0, "y": y0, "w": width, "h": height});
    if dtimes.iter().any(|seconds| *seconds > 0.0) {
        let time_sensitive = load_brush(ctx.workspace, &brush_name)
            .map(|(_, mut brush)| {
                if let Some(params) = merged_brush_params.as_ref() {
                    let _ = apply_brush_params(&mut brush, params);
                }
                brush.get(hokusai::BrushSetting::DabsPerSecond).base_value > 0.0
            })
            .unwrap_or(true);
        if !time_sensitive
            && !ctx
                .workspace
                .mark_time_warning_shown(&ctx.session, &brush_name)
        {
            value["warning"] = json!(
                "这支笔刷**不按时间出 dab** ✗：它的 `dabs_per_second` 是 0 ⇒ 它按**几何距离**出 dab，\
                 你给的时间戳**不会改变 dab 的密度**（笔迹的疏密不听时间）。\
                 **注意**：如果这支笔刷的 `speed1_*` 非零，时间仍会**通过速度映射**影响笔迹 \
                 （那是另一条通路 ✓，不是这条警告说的东西）。\
                 **想按时间出 dab** ⇒ 换一支 `dabs_per_second > 0` 的笔刷（`list_brushes` 可查），\
                 或用 `brush_params` 给这支设上（例如 `{\"dabs_per_second\": 200}` ✓）。"
            );
        }
    }
    {
        let spacing = args
            .get("grid_spacing")
            .and_then(Value::as_f64)
            .unwrap_or(200.0);
        let (canvas_w, canvas_h) = ctx
            .workspace
            .document_mut(&ctx.doc_id)
            .map(|document| (document.state().width, document.state().height))
            .unwrap_or((0, 0));
        value["anchors"] = json!({
            "mode": "data",
            "last_stroke": {
                "start": points.first().map(|(x, y, _)| json!([x, y])).unwrap_or(Value::Null),
                "end": points.last().map(|(x, y, _)| json!([x, y])).unwrap_or(Value::Null),
                "bbox": [x0, y0, width, height],
            },
            "grid": {"spacing": spacing, "origin": [0, 0]},
            "canvas": {"width": canvas_w, "height": canvas_h},
            "note": "锚点是**画布坐标**；缩略图与画布等比缩放，按 canvas 尺寸换算即可",
        });
    }
    value["fed_base"] = json!(fed_base);
    value["clipped"] = json!(clipped);
    if clipped {
        value["warnings"] = json!([format!(
            "笔迹有一部分在画布外 ⇒ 已被裁掉 ✓（画布 {doc_width}×{doc_height}，笔迹范围 \
             x {x0}..{x1}、y {y0}..{y1}）—— 画布外的墨不会落上，这不是坐标偏移 ✗"
        )]);
    }
    let mut b4_notes: Vec<String> = Vec::new();
    if let Some(note) = envelope_warning {
        b4_notes.push(note);
    }
    if args.get("color_to").is_some_and(color_has_alpha) {
        b4_notes.push(
            "`color_to.a` 目前被忽略：渐变只用单一 opacity，透明度请用 `opacity` 参数".to_owned(),
        );
    }
    if !b4_notes.is_empty() {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.extend(b4_notes.into_iter().map(|note| json!(note))),
            _ => value["warnings"] = json!(b4_notes),
        }
    }
    if let Some(hint) = short_stroke_hint {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(hint)),
            _ => value["warnings"] = json!([hint]),
        }
    }
    if let Some(report) = brush_params_report {
        if let Some(hint) = report.get("hint").and_then(Value::as_str) {
            match value.get_mut("warnings") {
                Some(Value::Array(items)) => items.push(json!(hint)),
                _ => value["warnings"] = json!([hint]),
            }
        }
        value["brush_params_report"] = report;
    }
    if value["ink_footprint_pixels"].as_u64().unwrap_or(0) > 0 && max_delta == 0 {
        let note = format!(
            "这一笔**落了 {} 个像素的墨，但画面一个像素都没变**（`max_channel_delta = 0`，基准见 `delta_regime`）\
             ⇒ 常见原因：① **太细**（`size` 小于一像素覆盖）② **太透明**（`opacity`／笔刷自带 opacity 太低）\
             ③ **颜色与背景几乎相同**（`color` 与文档背景差得太少）\
             **判据：`ink_footprint_pixels > 0` 只说明「墨落在足迹上」；`max_channel_delta = 0` 才说明「看不见」** ✓",
            value["ink_footprint_pixels"]
        );
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    for (key, source) in [("color", &color_source), ("color_to", &color_to_source)] {
        if let Some(alpha) = hex_alpha_dropped(source) {
            let note = format!(
                "`{key}` 用的 `#RRGGBBAA` 带半透明 alpha（{alpha}/255）⇒ 画笔颜色只取 RGB，\
                 这个 alpha **被忽略**（画面不会变透明）；透明度请用 `opacity` 参数"
            );
            match value.get_mut("warnings") {
                Some(Value::Array(items)) => items.push(json!(note)),
                _ => value["warnings"] = json!([note]),
            }
        }
    }
    if let Some(note) =
        mixed_color_space_warning(Some(&color_source), Some(&color_to_source), color_space)
    {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    if let Some(note) =
        default_linear_color_warning(Some(&color_source), Some(&color_to_source), color_space)
    {
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    Ok(value)
}

/// **智能填充**：输入形状 + 主方向，自动生成带人味的排线填充。
#[derive(Debug, Clone)]
pub enum PrimShape {
    /// 轴对齐矩形：左上角 `(x, y)`，宽 `w`、高 `h`。
    Rect {
        /// 左上角 x。
        x: f64,
        /// 左上角 y。
        y: f64,
        /// 宽。
        w: f64,
        /// 高。
        h: f64,
    },
    /// 椭圆：中心 `(cx, cy)`，半轴 `rx`、`ry`（`rx == ry` 时即圆）。
    Ellipse {
        /// 中心 x。
        cx: f64,
        /// 中心 y。
        cy: f64,
        /// x 半轴。
        rx: f64,
        /// y 半轴。
        ry: f64,
    },
    /// 任意多边形：顶点序列，隐式闭合。
    Polygon {
        /// 顶点序列。
        points: Vec<(f64, f64)>,
    },
    /// 任意路径（曲线/路径一、二期的数据模型）：结构化子路径 + 填充规则。
    Path {
        /// 结构化子路径（已过 `object::parse_path_subpaths` 校验）。
        subpaths: Vec<yanshi_render::path::Subpath>,
        /// 填充规则。
        fill_rule: yanshi_render::path::FillRule,
        /// 展平折线环（与 `subpaths` 一一对应，构造时派生，不单独落库）。
        rings: Vec<Vec<(f64, f64)>>,
    },
}

impl PrimShape {
    /// 由结构化子路径构造 path 形状：展平只在这里做一次（同一份
    pub fn from_path(
        subpaths: Vec<yanshi_render::path::Subpath>,
        fill_rule: yanshi_render::path::FillRule,
    ) -> PrimShape {
        let rings = subpaths
            .iter()
            .map(|sub| yanshi_render::path::flatten_subpath(sub, yanshi_render::path::FLATTEN_TOL))
            .collect();
        PrimShape::Path {
            subpaths,
            fill_rule,
            rings,
        }
    }

    /// 外接盒 `(x0, y0, x1, y1)`。
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            PrimShape::Rect { x, y, w, h } => (*x, *y, x + w, y + h),
            PrimShape::Ellipse { cx, cy, rx, ry } => (cx - rx, cy - ry, cx + rx, cy + ry),
            PrimShape::Polygon { points } => {
                if points.is_empty() {
                    (0.0, 0.0, 100.0, 100.0)
                } else {
                    let mut x0 = f64::MAX;
                    let mut y0 = f64::MAX;
                    let mut x1 = f64::MIN;
                    let mut y1 = f64::MIN;
                    for (px, py) in points {
                        x0 = x0.min(*px);
                        y0 = y0.min(*py);
                        x1 = x1.max(*px);
                        y1 = y1.max(*py);
                    }
                    (x0, y0, x1, y1)
                }
            }
            PrimShape::Path { rings, .. } => {
                let mut x0 = f64::INFINITY;
                let mut y0 = f64::INFINITY;
                let mut x1 = f64::NEG_INFINITY;
                let mut y1 = f64::NEG_INFINITY;
                for ring in rings {
                    for (px, py) in ring {
                        x0 = x0.min(*px);
                        y0 = y0.min(*py);
                        x1 = x1.max(*px);
                        y1 = y1.max(*py);
                    }
                }
                if x0.is_finite() {
                    (x0, y0, x1, y1)
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                }
            }
        }
    }

    /// 点是否在形状内。退化多边形（<3 点）退化为外接盒判定（与旧行为一致）。
    pub fn contains(&self, px: f64, py: f64) -> bool {
        match self {
            PrimShape::Rect { x, y, w, h } => px >= *x && px <= x + w && py >= *y && py <= y + h,
            PrimShape::Ellipse { cx, cy, rx, ry } => {
                if *rx <= 0.0 || *ry <= 0.0 {
                    return false;
                }
                let dx = (px - cx) / rx;
                let dy = (py - cy) / ry;
                dx * dx + dy * dy <= 1.0
            }
            PrimShape::Polygon { points } => {
                if points.len() < 3 {
                    let (bx0, by0, bx1, by1) = self.bbox();
                    return px >= bx0 && px <= bx1 && py >= by0 && py <= by1;
                }
                let mut inside = false;
                let n = points.len();
                let mut j = n - 1;
                for i in 0..n {
                    let (xi, yi) = points[i];
                    let (xj, yj) = points[j];
                    if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
                        inside = !inside;
                    }
                    j = i;
                }
                inside
            }
            PrimShape::Path {
                rings, fill_rule, ..
            } => {
                let refs: Vec<&[(f64, f64)]> = rings.iter().map(Vec::as_slice).collect();
                yanshi_render::path::rings_fill_contains(&refs, *fill_rule, (px, py))
            }
        }
    }

    /// 形状面积（rect 精确；ellipse π·rx·ry；polygon 鞋带公式）。
    pub fn area(&self) -> f64 {
        match self {
            PrimShape::Rect { w, h, .. } => w.max(0.0) * h.max(0.0),
            PrimShape::Ellipse { rx, ry, .. } => std::f64::consts::PI * rx.max(0.0) * ry.max(0.0),
            PrimShape::Polygon { points } => {
                let n = points.len();
                if n < 3 {
                    return 0.0;
                }
                let mut a = 0.0;
                for i in 0..n {
                    let (x0, y0) = points[i];
                    let (x1, y1) = points[(i + 1) % n];
                    a += x0 * y1 - x1 * y0;
                }
                a.abs() / 2.0
            }
            PrimShape::Path {
                subpaths,
                fill_rule,
                ..
            } => {
                let (x0, y0, x1, y1) = self.bbox();
                if x1 <= x0 || y1 <= y0 {
                    return 0.0;
                }
                let clip = yanshi_core::Bbox::new(x0.floor(), y0.floor(), x1.ceil(), y1.ceil());
                let coverage =
                    yanshi_render::geometry::path_coverage_clipped(subpaths, 4, &clip, *fill_rule);
                coverage.data.iter().map(|v| f64::from(*v)).sum()
            }
        }
    }

    /// 与旧代码 `shape_type` 字符串的对应：rect / circle / ellipse / polygon。
    pub fn kind_str(&self) -> &'static str {
        match self {
            PrimShape::Rect { .. } => "rect",
            PrimShape::Ellipse { rx, ry, .. } => {
                if (rx - ry).abs() < 1e-9 {
                    "circle"
                } else {
                    "ellipse"
                }
            }
            PrimShape::Polygon { .. } => "polygon",
            PrimShape::Path { .. } => "path",
        }
    }

    /// 外层为多边形时返回顶点（非多边形返回空）。
    pub fn polygon_points(&self) -> Vec<(f64, f64)> {
        match self {
            PrimShape::Polygon { points } => points.clone(),
            _ => vec![],
        }
    }
}

pub(super) const SMUDGE_BUDGET_MS: f64 = 30_000.0;
pub(super) const SMUDGE_COST_PER_PX3_MS: f64 = 3.5e-4;

pub(super) fn smudge_stroke_cost_ms(path_len_px: f64, radius_px: f64) -> f64 {
    path_len_px * radius_px * radius_px * SMUDGE_COST_PER_PX3_MS
}

pub(super) const SMUDGE_SPLIT_SAFETY: f64 = 0.9;
pub(super) const SMUDGE_SPLIT_MAX_SEGMENTS: usize = 64;
pub(super) const SMUDGE_SPLIT_MIN_SEGMENT_PX: f64 = 100.0;

pub(super) struct SmudgeSplitPlan {
    /// 段数（≥ 2）。
    pub segments: usize,
}

pub(super) fn smudge_split_segment_limit_px(radius_px: f64) -> f64 {
    SMUDGE_BUDGET_MS / (radius_px * radius_px * SMUDGE_COST_PER_PX3_MS) * SMUDGE_SPLIT_SAFETY
}

pub(super) fn smudge_split_plan(path_len_px: f64, radius_px: f64) -> Option<SmudgeSplitPlan> {
    if path_len_px <= 0.0 || radius_px <= 0.0 {
        return None;
    }
    if smudge_stroke_cost_ms(path_len_px, radius_px) <= SMUDGE_BUDGET_MS {
        return None;
    }
    let limit = smudge_split_segment_limit_px(radius_px);
    if limit < SMUDGE_SPLIT_MIN_SEGMENT_PX {
        return None;
    }
    let segments = (path_len_px / limit).ceil() as usize;
    if !(2..=SMUDGE_SPLIT_MAX_SEGMENTS).contains(&segments) {
        return None;
    }
    Some(SmudgeSplitPlan { segments })
}

pub(super) fn smudge_reach_px(brush: &hokusai::Brush) -> Option<f64> {
    let smudge_amount = brush.get(hokusai::BrushSetting::Smudge).base_value;
    if smudge_amount <= 0.0 {
        return None;
    }
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let drag_length =
        radius_evaluated_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0) * radius_px;
    if drag_length <= 0.0 {
        return None;
    }
    Some(drag_length + radius_px + 2.0)
}

pub(super) fn split_points_by_arclength(
    points: &[(f64, f64, f64)],
    segments: usize,
) -> Vec<Vec<(f64, f64, f64)>> {
    if segments < 2 || points.len() < 2 {
        return vec![points.to_vec()];
    }
    let mut cumulative = Vec::with_capacity(points.len());
    cumulative.push(0.0);
    for w in points.windows(2) {
        let leg = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
        cumulative.push(cumulative.last().copied().unwrap_or(0.0) + leg);
    }
    let total = cumulative.last().copied().unwrap_or(0.0);
    if total <= 0.0 {
        return vec![points.to_vec()];
    }
    let at = |distance: f64| -> (f64, f64, f64) {
        if distance <= 0.0 {
            return points[0];
        }
        if distance >= total {
            return points[points.len() - 1];
        }
        for i in 0..points.len() - 1 {
            let (a, b) = (cumulative[i], cumulative[i + 1]);
            if b > a && distance >= a && distance <= b {
                let t = (distance - a) / (b - a);
                return (
                    points[i].0 + (points[i + 1].0 - points[i].0) * t,
                    points[i].1 + (points[i + 1].1 - points[i].1) * t,
                    points[i].2 + (points[i + 1].2 - points[i].2) * t,
                );
            }
        }
        points[points.len() - 1]
    };
    (0..segments)
        .map(|i| {
            let start = total * i as f64 / segments as f64;
            let end = total * (i + 1) as f64 / segments as f64;
            let mut seg = vec![at(start)];
            for (j, point) in points.iter().enumerate() {
                if cumulative[j] > start && cumulative[j] < end {
                    seg.push(*point);
                }
            }
            seg.push(at(end));
            seg
        })
        .collect()
}

pub(super) fn split_dtimes_by_arclength(
    points: &[(f64, f64, f64)],
    dtimes: &[f64],
    segments: usize,
) -> Option<Vec<Vec<f64>>> {
    if dtimes.len() != points.len() {
        return None;
    }
    let triples: Vec<(f64, f64, f64)> = points
        .iter()
        .zip(dtimes.iter())
        .map(|(&(x, y, _), &t)| (x, y, t))
        .collect();
    Some(
        split_points_by_arclength(&triples, segments)
            .into_iter()
            .map(|seg| seg.into_iter().map(|(_, _, t)| t).collect())
            .collect(),
    )
}

pub(super) fn brush_points_path_len_px(points: &[(f64, f64, f64)]) -> f64 {
    points
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum()
}

pub(super) fn smudge_step_amount(amount: f64, radius_px: f64, brush: &hokusai::Brush) -> f64 {
    if amount <= 0.0 || amount >= 1.0 || radius_px <= 0.0 {
        return amount.clamp(0.0, 1.0);
    }
    let dpar = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerActualRadius)
            .base_value,
    );
    let dpbr = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerBasicRadius)
            .base_value,
    );
    let dabs_per_px = (dpar + dpbr) / radius_px;
    if dabs_per_px <= 0.0 || !dabs_per_px.is_finite() {
        return amount;
    }
    let spacing_px = 1.0 / dabs_per_px;
    1.0 - (1.0 - amount).powf(2.0 / spacing_px)
}

pub(super) fn check_smudge_budget(
    brush: &hokusai::Brush,
    points: &[(f64, f64, f64)],
    size: Option<f64>,
) -> Result<()> {
    let smudge_amount = brush.get(hokusai::BrushSetting::Smudge).base_value;
    if smudge_amount <= 0.0 {
        return Ok(());
    }
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let drag_length =
        radius_evaluated_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0) * radius_px;
    if drag_length <= 0.0 {
        return Ok(());
    }
    let path_len: f64 = points
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    let predicted_ms = smudge_stroke_cost_ms(path_len, radius_px);
    if predicted_ms > SMUDGE_BUDGET_MS {
        crate::tools::bail_invalid!("这一笔涂抹成本太高：预测约 {:.0} 秒（路径 {:.0} px × 半径 {:.0} px，预算 30 秒）⇒ 涂抹笔刷的印章成本随半径平方增长。改法（任选）：把 size 从 {:.0} 改小，或把路径拆成几笔，或把 brush_params.smudge_length 改小。（smudge = {smudge_amount}，拖曳长度 {drag_length:.1} px）", predicted_ms / 1000.0, path_len, radius_px, size.unwrap_or(radius_px * 2.0), );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_brush(
    ctx: &mut ToolContext<'_>,
    brush_name: &str,
    points: &[(f64, f64, f64)],
    size: Option<f64>,
    color: Option<&Value>,
    color_to: Option<&Value>,
    opacity: Option<f64>,
    hardness: Option<f64>,
    feed_base: bool,
    read_layer: Option<&str>,
    brush_params: Option<&Value>,
    color_mixing: yanshi_render::color::ColorMixing,
    dtimes: &[f64],
    background: Option<[u8; 4]>,
    sensors: BrushSensors,
    color_space: Option<yanshi_render::color::ColorSpace>,
) -> Result<BrushPaint> {
    paint_brush_ext(
        ctx,
        brush_name,
        points,
        None,
        size,
        None,
        color,
        color_to,
        opacity,
        hardness,
        feed_base,
        read_layer,
        brush_params,
        color_mixing,
        dtimes,
        background,
        sensors,
        color_space,
        0.0,
        StrokeAccumMode::Default,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_brush_ext(
    ctx: &mut ToolContext<'_>,
    brush_name: &str,
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    size: Option<f64>,
    explicit_width_range: Option<(f64, f64)>,
    color: Option<&Value>,
    color_to: Option<&Value>,
    opacity: Option<f64>,
    hardness: Option<f64>,
    feed_base: bool,
    read_layer: Option<&str>,
    brush_params: Option<&Value>,
    color_mixing: yanshi_render::color::ColorMixing,
    dtimes: &[f64],
    background: Option<[u8; 4]>,
    sensors: BrushSensors,
    color_space: Option<yanshi_render::color::ColorSpace>,
    extra_pad_px: f64,
    accum_mode: StrokeAccumMode,
) -> Result<BrushPaint> {
    let (name, mut brush) = load_brush(ctx.workspace, brush_name)?;
    brush.viewzoom = sensors.viewzoom;
    brush.barrel_rotation = sensors.barrel_rotation_deg;
    if let Some(opacity) = opacity {
        brush.set(
            hokusai::BrushSetting::Opaque,
            hokusai::SettingValue::constant(opacity.clamp(0.0, 1.0) as f32),
        );
    }
    if let Some(hardness) = hardness {
        brush.set(
            hokusai::BrushSetting::Hardness,
            hokusai::SettingValue::constant(hardness.clamp(0.0, 1.0) as f32),
        );
    }
    if let Some(value) = color {
        if !value.is_null() {
            let (hue, sat, value) = brush_color_to_hsv_with_space(value, color_space)?;
            brush.set(
                hokusai::BrushSetting::ColorH,
                hokusai::SettingValue::constant(hue),
            );
            brush.set(
                hokusai::BrushSetting::ColorS,
                hokusai::SettingValue::constant(sat),
            );
            brush.set(
                hokusai::BrushSetting::ColorV,
                hokusai::SettingValue::constant(value),
            );
        }
    }
    if let Some((w_min, w_max)) = explicit_width_range {
        // V3 P1-1：按笔刷硬度/椭圆度/合成模式精确标定 1:1 FWHM 像素宽度（误差 ≤ ±10%）
        let cal_r = calibrated_explicit_width_radius(&brush, &name, w_max, accum_mode);
        let cal_r_min = calibrated_explicit_width_radius(&brush, &name, w_min, accum_mode);
        let aa =
            f64::from(brush.get(hokusai::BrushSetting::AntiAliasing).base_value).clamp(0.0, 2.0);
        // 细端（w_min 较小时）扣除 libmypaint 抗锯齿固定外扩半径，避免 2–3px 细笔被 AA 虚胖
        let eff_r_min = if w_min < w_max && w_min <= 4.0 && aa > 0.1 {
            (cal_r_min - 0.28 * aa).max(0.45)
        } else {
            cal_r_min
        };
        let log_max = libm::log(cal_r) as f32;
        let log_offset_min = libm::log((eff_r_min / cal_r).clamp(0.01, 1.0)) as f32;
        brush.set(
            hokusai::BrushSetting::Radius,
            hokusai::SettingValue {
                base_value: log_max,
                inputs: vec![hokusai::InputMapping {
                    input: hokusai::BrushInput::Pressure,
                    points: vec![(0.0, log_offset_min), (0.05, log_offset_min), (1.0, 0.0)],
                }],
                unknown_inputs: std::collections::BTreeMap::new(),
            },
        );
    } else if let Some(diameter) = size {
        if diameter <= 0.0 {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "size 必须大于 0"
            ));
        }
        let log_r = libm::log(diameter / 2.0) as f32;
        // 中国毛笔预设（maobi-*）保留压感与侧锋倾角半径曲线，确保低压力可收出针尖出锋；
        // 其余常规笔刷沿用恒定半径覆盖，避免破坏既有笔刷尺寸回归基线。
        if name.starts_with("maobi-") {
            let mut radius_setting = brush.get(hokusai::BrushSetting::Radius).clone();
            radius_setting.base_value = log_r;
            brush.set(hokusai::BrushSetting::Radius, radius_setting);
        } else {
            brush.set(
                hokusai::BrushSetting::Radius,
                hokusai::SettingValue::constant(log_r),
            );
        }
    }

    let owned_points: Vec<(f64, f64, f64)>;
    let mut short_stroke_hint: Option<String> = None;
    let points: &[(f64, f64, f64)] = {
        let radius = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
        let opaque = brush.get(hokusai::BrushSetting::Opaque).base_value;
        let dabs_sum = f64::from(
            brush
                .get(hokusai::BrushSetting::DabsPerActualRadius)
                .base_value,
        ) + f64::from(
            brush
                .get(hokusai::BrushSetting::DabsPerBasicRadius)
                .base_value,
        );
        let total_len: f64 = points
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .sum();
        if radius.is_finite()
            && radius > 0.0
            && opaque > 0.0
            && dabs_sum > 0.0
            && total_len.is_finite()
            && total_len < (radius / dabs_sum) * 1.15
        {
            let spacing = radius / dabs_sum;
            let trigger = spacing * 1.15;
            match extend_short_path(points, trigger, spacing * 1.5) {
                Some(extended) => {
                    let n = points.len();
                    let size_text = match size {
                        Some(sz) => format!("{sz}"),
                        None => format!("{:.1}", radius * 2.0),
                    };
                    short_stroke_hint = Some(format!(
                        "短笔触兜底：原路径太短（{n} 个点、路径总长 {total_len:.1}px，撑不满一个 dab 间距约 {spacing:.1}px，size={size_text}）⇒ 起笔处不动、沿末段方向延长至 {:.1}px，已落下一枚 dab；这不代表整支笔刷不可用，想要更长的笔触请加长路径",
                        spacing * 1.5
                    ));
                    owned_points = extended;
                    &owned_points
                }
                None => points,
            }
        } else {
            points
        }
    };

    if let Some(factor) = color.and_then(|value| color_alpha_factor(value, color_space)) {
        if factor < 1.0 {
            let base = match opacity {
                Some(given) => given,
                None => brush.get(hokusai::BrushSetting::Opaque).base_value as f64,
            };
            brush.set(
                hokusai::BrushSetting::Opaque,
                hokusai::SettingValue::constant((base * factor).clamp(0.0, 1.0) as f32),
            );
        }
    }

    let mut state = hokusai::BrushState::default();
    prime_stroke_total_length(&mut state, points);
    let mut surface = hokusai::tile_mem::MemSurface::new();
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .unwrap_or((0, 0));
    let brush_params_report = if let Some(params) = brush_params {
        let report = apply_brush_params_with_mode(&mut brush, params, false)?;
        Some(report.to_json())
    } else {
        None
    };
    // P0-4: 按笔刷实际散射/随机半径/湿墨渗化半径外扩渲染与采样包围盒，
    // 彻底消除 dry_brush / textured_ink / Flat2#1 在大尺寸下的 64×64 瓦片矩形裁切。
    let effective_pad = brush_effective_padding(&brush, size, extra_pad_px);
    let unclamped_region =
        PaintRegion::from_bounds(brush_stroke_region_padded(points, effective_pad));
    let seed_region = unclamped_region.clamped(canvas_width, canvas_height);
    if let Some([r, g, b, a]) = background {
        let (w, h) = (seed_region.width as i32, seed_region.height as i32);
        if w > 0 && h > 0 {
            let mut flat = Vec::with_capacity(w as usize * h as usize * 4);
            for _ in 0..(w * h) {
                flat.extend_from_slice(&[r, g, b, a]);
            }
            yanshi_render::brush::feed_base(
                &mut surface,
                seed_region.x0,
                seed_region.y0,
                w,
                h,
                &flat,
            );
        }
    }
    let reads_canvas = feed_base && brush_reads_the_canvas(&brush);
    check_smudge_budget(&brush, points, size)?;
    let base_started = std::time::Instant::now();
    if reads_canvas {
        let bbox = yanshi_core::Bbox::new(
            seed_region.x0 as f64,
            seed_region.y0 as f64,
            seed_region.width as f64,
            seed_region.height as f64,
        );
        let base_result = match read_layer {
            Some(layer_id) => ctx
                .workspace
                .render_region_layer_rgba(&ctx.doc_id, bbox, layer_id),
            None => ctx.workspace.render_region_raw(&ctx.doc_id, bbox),
        };
        if let Ok((base_width, base_height, base)) = base_result {
            let base_ok = base_width as usize == seed_region.width
                && base_height as usize == seed_region.height
                && base.len() >= seed_region.width * seed_region.height * 4;
            if !base_ok {
                eprintln!(
                    "  底图尺寸不符（要 {}×{}，拿到 {}×{}）⇒ 这次不喂底图（涂抹类笔刷将没有东西可抹）",
                    seed_region.width, seed_region.height, base_width, base_height
                );
            }
            if base_ok {
                let fed =
                    feed_base_edge_clamped(&mut surface, seed_region, unclamped_region, &base);
                if !fed {
                    eprintln!("  底图尺寸不符 ⇒ 这次不喂底图（涂抹类笔刷将没有东西可抹）");
                }
            }
        }
    }
    ctx.time(Phase::Raster, base_started);
    let before_pixels = if reads_canvas {
        Some(read_surface_region(&surface, seed_region).0)
    } else {
        None
    };
    // BUG-01: When smudge > 0 on a transparent/sparse layer, sample underlying alpha along
    // the stroke path. If sampled_alpha < 0.05, degrade to pure paint deposit (smudge = 0)
    // so blank transparent pixels are never mixed into pale/white spots or bleached washes;
    // otherwise scale effective_smudge = smudge * sampled_alpha.
    let mut skip_smudge = false;
    let caller_overrode_smudge = brush_params
        .and_then(Value::as_object)
        .is_some_and(|map| map.contains_key("smudge"));
    if reads_canvas && caller_overrode_smudge && !brush_is_pure_eraser(&brush) {
        let has_smudge = {
            let sv = brush.get(hokusai::BrushSetting::Smudge);
            sv.base_value > 0.0 || !sv.inputs.is_empty()
        };
        if has_smudge {
            if let Some(before) = before_pixels.as_deref() {
                let mut max_alpha = 0.0_f32;
                let rw = seed_region.width as i32;
                let rh = seed_region.height as i32;
                for &(px, py, _) in points {
                    let cx = (px.round() as i32) - seed_region.x0;
                    let cy = (py.round() as i32) - seed_region.y0;
                    for dy in -2..=2 {
                        let sy = cy + dy;
                        if sy < 0 || sy >= rh {
                            continue;
                        }
                        for dx in -2..=2 {
                            let sx = cx + dx;
                            if sx < 0 || sx >= rw {
                                continue;
                            }
                            let off = ((sy as usize) * seed_region.width + (sx as usize)) * 4 + 3;
                            if let Some(&a) = before.get(off) {
                                let af = f32::from(a) / 255.0;
                                if af > max_alpha {
                                    max_alpha = af;
                                }
                            }
                        }
                    }
                }
                if max_alpha < 0.05 {
                    brush.set(
                        hokusai::BrushSetting::Smudge,
                        hokusai::SettingValue::constant(0.0),
                    );
                    skip_smudge = true;
                }
            }
        }
    }
    let use_max_surface = accum_mode == StrokeAccumMode::MaxThenComposite
        && !reads_canvas
        && background.is_none()
        && seed_region.width > 0
        && seed_region.height > 0;
    if use_max_surface {
        // 单笔独立 max 缓冲无自叠累加，关闭 libmypaint 的 opaque_linearize 以保持真实目标 opacity
        brush.set(
            hokusai::BrushSetting::OpaqueLinearize,
            hokusai::SettingValue::constant(0.0),
        );
    }
    let stamp_started = std::time::Instant::now();
    let mut max_surface_opt = if use_max_surface {
        Some(MaxAlphaSurface::new(
            seed_region.x0,
            seed_region.y0,
            seed_region.width,
            seed_region.height,
        ))
    } else {
        None
    };
    let steps = if let Some(ref mut max_surf) = max_surface_opt {
        match color_to {
            Some(color_to) => {
                let Some(from) = color else {
                    return Err(crate::tools::err_detail!(InvalidArgument, "要给 color_to（一笔多色）就必须同时给 color ✓：起点色不猜 —— 不给的话只能拿 .myb 自带色当起点 ✗，画面会与调用方以为的不一样 ✓"));
                };
                let from_bytes = brush_color_to_srgb_bytes_with_space(from, color_space)?;
                let to_bytes = brush_color_to_srgb_bytes_with_space(color_to, color_space)?;
                let dense = densify_for_ramp(points, 4.0, 128);
                let seats = dense.len().saturating_sub(1);
                let mut previous: Option<(f64, f64, f64)> = None;
                let mut steps = 0usize;
                let mut cursor = 0usize;
                while cursor < seats {
                    ctx.check_cancelled()?;
                    let t = if seats == 0 {
                        0.0
                    } else {
                        cursor as f64 / seats as f64
                    };
                    let bytes = yanshi_render::color::mix_colors(
                        color_mixing,
                        from_bytes,
                        to_bytes,
                        t as f32,
                    );
                    let (hue, saturation, value) =
                        yanshi_render::color::rgb_to_hsv(bytes[0], bytes[1], bytes[2]);
                    brush.set(
                        hokusai::BrushSetting::ColorH,
                        hokusai::SettingValue::constant(hue),
                    );
                    brush.set(
                        hokusai::BrushSetting::ColorS,
                        hokusai::SettingValue::constant(saturation),
                    );
                    brush.set(
                        hokusai::BrushSetting::ColorV,
                        hokusai::SettingValue::constant(value),
                    );
                    let dense_tilts = tilts.map(|t| resample_tilts_to_len(t, dense.len()));
                    let seg_tilt_slice = dense_tilts.as_deref().map(|t| &t[cursor..=cursor + 1]);
                    steps += stamp_stroke_max_alpha(
                        &brush,
                        &mut state,
                        max_surf,
                        &dense[cursor..=cursor + 1],
                        seg_tilt_slice,
                        &mut previous,
                        dtimes,
                        sensors,
                    );
                    cursor += 1;
                }
                steps
            }
            None => {
                let mut previous_here = None;
                let aligned_tilts = tilts.map(|t| resample_tilts_to_len(t, points.len()));
                stamp_stroke_max_alpha(
                    &brush,
                    &mut state,
                    max_surf,
                    points,
                    aligned_tilts.as_deref(),
                    &mut previous_here,
                    dtimes,
                    sensors,
                )
            }
        }
    } else {
        match color_to {
            Some(color_to) => {
                let Some(from) = color else {
                    return Err(crate::tools::err_detail!(InvalidArgument, "要给 color_to（一笔多色）就必须同时给 color ✓：起点色不猜 —— 不给的话只能拿 .myb 自带色当起点 ✗，画面会与调用方以为的不一样 ✓"));
                };
                let from_bytes = brush_color_to_srgb_bytes_with_space(from, color_space)?;
                let to_bytes = brush_color_to_srgb_bytes_with_space(color_to, color_space)?;
                let dense = densify_for_ramp(points, 4.0, 128);
                let seats = dense.len().saturating_sub(1);
                let mut previous: Option<(f64, f64, f64)> = None;
                let mut steps = 0usize;
                let mut cursor = 0usize;
                while cursor < seats {
                    ctx.check_cancelled()?;
                    let t = if seats == 0 {
                        0.0
                    } else {
                        cursor as f64 / seats as f64
                    };
                    let bytes = yanshi_render::color::mix_colors(
                        color_mixing,
                        from_bytes,
                        to_bytes,
                        t as f32,
                    );
                    let (hue, saturation, value) =
                        yanshi_render::color::rgb_to_hsv(bytes[0], bytes[1], bytes[2]);
                    brush.set(
                        hokusai::BrushSetting::ColorH,
                        hokusai::SettingValue::constant(hue),
                    );
                    brush.set(
                        hokusai::BrushSetting::ColorS,
                        hokusai::SettingValue::constant(saturation),
                    );
                    brush.set(
                        hokusai::BrushSetting::ColorV,
                        hokusai::SettingValue::constant(value),
                    );
                    let dense_tilts = tilts.map(|t| resample_tilts_to_len(t, dense.len()));
                    let seg_tilt_slice = dense_tilts.as_deref().map(|t| &t[cursor..=cursor + 1]);
                    steps += stamp_stroke_from_with_tilts(
                        &brush,
                        &mut state,
                        &mut surface,
                        &dense[cursor..=cursor + 1],
                        seg_tilt_slice,
                        &mut previous,
                        dtimes,
                        sensors,
                        skip_smudge,
                    );
                    cursor += 1;
                }
                steps
            }
            None => {
                if std::env::var_os("YANSHI_OPEN_TIMING").is_some() {
                    let radius = brush.get(hokusai::BrushSetting::Radius).base_value;
                    let opaque = brush.get(hokusai::BrushSetting::Opaque).base_value;
                    let hard = brush.get(hokusai::BrushSetting::Hardness).base_value;
                    let dabs_basic = brush
                        .get(hokusai::BrushSetting::DabsPerBasicRadius)
                        .base_value;
                    let dabs_actual = brush
                        .get(hokusai::BrushSetting::DabsPerActualRadius)
                        .base_value;
                    eprintln!(
                    "stamp_input side=server radius={radius:?} opaque={opaque:?} hardness={hard:?} dabs_basic={dabs_basic:?} dabs_actual={dabs_actual:?} points={points:?}"
                );
                }
                {
                    let mut previous_here = None;
                    let aligned_tilts = tilts.map(|t| resample_tilts_to_len(t, points.len()));
                    let steps = stamp_stroke_from_with_tilts(
                        &brush,
                        &mut state,
                        &mut surface,
                        points,
                        aligned_tilts.as_deref(),
                        &mut previous_here,
                        dtimes,
                        sensors,
                        skip_smudge,
                    );
                    if std::env::var_os("YANSHI_OPEN_TIMING").is_some() {
                        eprintln!("stamp_steps side=server steps={steps}");
                    }
                    steps
                }
            }
        }
    };
    ctx.time(Phase::Raster, stamp_started);

    let background_rgb: Vec<u8> = {
        let background = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| document.state().background.clone())
            .unwrap_or(Value::Null);
        (0..3)
            .map(|channel| {
                background
                    .get(["r", "g", "b"][channel])
                    .and_then(Value::as_u64)
                    .map(|value| value.min(255) as u8)
                    .unwrap_or(255)
            })
            .collect()
    };
    let region = seed_region;
    let read_started = std::time::Instant::now();
    let (mut rgba, mut painted) = if let Some(max_surf) = max_surface_opt {
        max_surf.into_rgba_and_count()
    } else {
        read_surface_region(&surface, region)
    };
    if reads_canvas {
        let paint_size = size.unwrap_or(20.0);
        let deposit = brush_deposit_mask(&brush, paint_size, points, region, dtimes);
        let before = before_pixels.as_deref().unwrap_or(&[]);
        const CANVAS_DRIFT_TOLERANCE: i32 = 3;
        for index in (0..rgba.len()).step_by(4) {
            let deposited = deposit.get(index + 3).copied().unwrap_or(0) > 0;
            let moved = before.len() >= index + 4
                && (0..4).any(|channel| {
                    (i32::from(rgba[index + channel]) - i32::from(before[index + channel])).abs()
                        > CANVAS_DRIFT_TOLERANCE
                });
            if !(deposited || moved) {
                if rgba[index] != 0
                    || rgba[index + 1] != 0
                    || rgba[index + 2] != 0
                    || rgba[index + 3] != 0
                {
                    painted -= 1;
                }
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = 0;
            }
        }
    }
    let is_erase = reads_canvas && brush_is_pure_eraser(&brush);
    if is_erase {
        if let Some(before) = before_pixels.as_deref() {
            let mut erased = 0usize;
            for index in (0..rgba.len()).step_by(4) {
                let base_a = before.get(index + 3).copied().unwrap_or(0) as u32;
                if base_a == 0 {
                    rgba[index] = 0;
                    rgba[index + 1] = 0;
                    rgba[index + 2] = 0;
                    rgba[index + 3] = 0;
                    continue;
                }
                let surf_a = u32::from(rgba[index + 3]);
                let s = if surf_a >= base_a {
                    0
                } else {
                    ((base_a - surf_a) * 255 / base_a) as u8
                };
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = s;
                if s != 0 {
                    erased += 1;
                }
            }
            painted = erased;
        }
    }
    let (max_delta, delta_distribution) = {
        let mut max_delta: u8 = 0;
        let mut hist = [0u32; 256];
        let delta_before: Option<Vec<u8>> = if reads_canvas {
            let bbox = yanshi_core::Bbox::new(
                region.x0 as f64,
                region.y0 as f64,
                region.width as f64,
                region.height as f64,
            );
            match ctx.workspace.render_region_raw(&ctx.doc_id, bbox) {
                Ok((width, height, pixels))
                    if width as usize == region.width
                        && height as usize == region.height
                        && pixels.len() >= region.width * region.height * 4 =>
                {
                    Some(pixels)
                }
                _ => None,
            }
        } else {
            None
        };
        let before = delta_before.as_deref().or(before_pixels.as_deref());
        for index in (0..rgba.len()).step_by(4) {
            if before.is_none() && rgba[index + 3] == 0 {
                continue;
            }
            let mut delta: u8 = 0;
            for channel in 0..4 {
                let background_byte =
                    |channel: usize| -> u8 { *background_rgb.get(channel).unwrap_or(&255) };
                let old_byte = before
                    .and_then(|pixels| pixels.get(index + channel))
                    .copied()
                    .unwrap_or_else(|| background_byte(channel));
                let current = if before.is_some() {
                    if channel == 3 {
                        continue;
                    }
                    let alpha = i32::from(rgba[index + 3]);
                    (i32::from(rgba[index + channel]) * alpha + i32::from(old_byte) * (255 - alpha))
                        / 255
                } else if channel == 3 {
                    continue;
                } else {
                    let alpha = i32::from(rgba[index + 3]);
                    let base = i32::from(background_byte(channel));
                    (i32::from(rgba[index + channel]) * alpha + base * (255 - alpha)) / 255
                };
                let diff = current - i32::from(old_byte);
                let diff = u8::try_from(diff.unsigned_abs().min(255)).unwrap_or(255);
                delta = delta.max(diff);
            }
            max_delta = max_delta.max(delta);
            if delta > 0 {
                hist[delta as usize] += 1;
            }
        }
        (max_delta, delta_distribution(&hist))
    };

    ctx.time(Phase::Raster, read_started);
    // PERF-04: `min_dab_guarantee: true` — if a short path produced 0 dabs (and opacity > 0, not pure eraser),
    // force 1 valid dab at the path midpoint with current pressure so intentional dots/accents never fail.
    let min_dab_guarantee = brush_params
        .and_then(Value::as_object)
        .and_then(|m| m.get("_min_dab_guarantee"))
        .is_some();
    if painted == 0
        && min_dab_guarantee
        && !is_erase
        && brush.get(hokusai::BrushSetting::Opaque).base_value > 0.0
        && !points.is_empty()
    {
        let mid = points[points.len() / 2];
        let mx = mid.0;
        let my = mid.1;
        let mp = mid.2.clamp(0.35, 1.0);
        let r_px = size.map(|s| (s * 0.5).max(1.0)).unwrap_or_else(|| {
            f64::from(brush.get(hokusai::BrushSetting::Radius).base_value)
                .exp()
                .clamp(1.0, 256.0)
        });
        let color_bytes = color
            .and_then(|c| brush_color_to_srgb_bytes_with_space(c, color_space).ok())
            .unwrap_or([32, 32, 32]);
        let eff_opacity = opacity
            .unwrap_or_else(|| f64::from(brush.get(hokusai::BrushSetting::Opaque).base_value))
            .clamp(0.05, 1.0);
        let x0_i = region.x0;
        let y0_i = region.y0;
        let rw = region.width;
        let rh = region.height;
        let dx_min = ((mx - r_px).floor() as i32 - x0_i).max(0) as usize;
        let dx_max = ((mx + r_px).ceil() as i32 - x0_i).min(rw as i32 - 1).max(0) as usize;
        let dy_min = ((my - r_px).floor() as i32 - y0_i).max(0) as usize;
        let dy_max = ((my + r_px).ceil() as i32 - y0_i).min(rh as i32 - 1).max(0) as usize;
        let inv_r = 1.0 / r_px.max(1.0);
        for py in dy_min..=dy_max {
            let wy = (y0_i + py as i32) as f64 + 0.5 - my;
            for px in dx_min..=dx_max {
                let wx = (x0_i + px as i32) as f64 + 0.5 - mx;
                let dist = (wx * wx + wy * wy).sqrt() * inv_r;
                if dist <= 1.0 {
                    let falloff = (1.0 - dist * dist).powf(1.2);
                    let a = (falloff * eff_opacity * mp * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    if a > 0 {
                        let off = (py * rw + px) * 4;
                        if off + 3 < rgba.len() {
                            if rgba[off + 3] == 0 {
                                painted += 1;
                            }
                            rgba[off] = color_bytes[0];
                            rgba[off + 1] = color_bytes[1];
                            rgba[off + 2] = color_bytes[2];
                            rgba[off + 3] = rgba[off + 3].max(a);
                        }
                    }
                }
            }
        }
    }
    if painted == 0 {
        let smudge = brush.get(hokusai::BrushSetting::Smudge).base_value;
        if smudge > 0.0 {
            return Err(crate::tools::err_detail!(PreconditionFailed, format!("这一笔没落下任何像素 ⇒ 笔刷「{name}」是**涂抹类**（smudge={smudge}）✓：它靠**抹开画布上已有的颜色**工作 ⇒ 这块区域上大概**还没有颜色**可抹 ✓。**怎么改（三条，按省事排序）**：① **先铺底色再抹** —— 用一支不透明的笔刷（如 `100%_Opaque`）在这块地方画一笔，然后再用这支涂抹笔刷抹 ✓（湿画法里「先铺后揉」就是这个顺序 ✓）；② **用 `swatch_brush_strokes` 试它之前，也先铺一层底色** ✓（swatch 不写文档 ⇒ 铺底色那笔可以随便画 ✓）；③ 换一块**已经有颜色**的区域试，或换一支 **非涂抹**（`smudge = 0`）的笔刷 ✓。" )));
        }
        let opaque = brush.get(hokusai::BrushSetting::Opaque).base_value;
        if opaque <= 0.0 {
            return Err(crate::tools::err_detail!(PreconditionFailed, "这一笔没落下任何像素 ⇒ 有效 opacity 是 0（`color.a=0` 或 `opacity: 0`）✓：透明度为 0 的笔本来就不会落墨 ✓，不是路径太短、也不是笔刷不对 ✓。**想要墨** ⇒ 把 `color.a` / `opacity` 设大；**想要的就是透明** ⇒ 这笔不用画 ✓。" .to_owned()));
        }
        if brush.get(hokusai::BrushSetting::Eraser).base_value > 0.0 {
            return Err(crate::tools::err_detail!(PreconditionFailed, format!("笔刷「{name}」启用了 eraser，但这次没有产生可提交的擦除结果。这不能证明路径太短，继续加长路径不是可靠的恢复办法。请先确认目标图层已有颜料；若仍无变化，请用专用 erase 工具（data.points/size/hardness/opacity）擦除同一图层，并保留本次参数供排查。" )));
        }
        let dabs_basic = brush
            .get(hokusai::BrushSetting::DabsPerBasicRadius)
            .base_value;
        let hint: String = if dabs_basic <= 0.0 {
            let n = points.len();
            let path_len: f64 = points
                .windows(2)
                .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
                .sum();
            let advice: String = match size {
                Some(sz) if path_len < sz => format!(
                    "① **加长路径**（本笔 {n} 点、总长 {path_len:.1}px，而 size={sz}px ⇒ 比值 {:.2} ⇒ \
                     **路径撑不满一个 dab 间距**）✓；② 若确实想用大笔刷，再**加大 size**（但对本笔无用）；\
                     ③ 换一支能画的笔刷",
                    path_len / sz
                ),
                _ => format!(
                    "① **加长路径**（本笔 {n} 点、总长 {path_len:.1}px）✓；② 加大 size；③ 换一支能画的笔刷"
                ),
            };
            let cause: String = match size {
                Some(sz) if path_len < sz => format!(
                    "**路径太短**（撑不满一个 dab 间距：总长 {path_len:.1}px，size={sz}px ⇒ 比值 {:.2}）",
                    path_len / sz
                ),
                _ => "**这一笔没落下任何像素**".to_string(),
            };
            format!(
                "（`painted_pixels=0`）⇒ {cause} ⇒ \
                 `size={size:?}` ⇒ 半径约 size/2 px ⇒ 0 墨的原因是**路径撑不满 dab 间距** \
                 （间距 ≈ 半径 / dabs_per_basic_radius，本笔 dabs_per_basic_radius=0 时间距钳在下限 1.0px）。\
                 **不是抗锯齿**：P2-13 已修掉 AA 那档——`stroke.rs` 的抗锯齿分支在 `hardness` 将变负时\
                 **跳过调整**，保留原半径/硬度，小 size 也能落墨 \
                 （`calligraphy` size=1/2/3 在短/长路径上都落墨，见 `tool-calligraphy-small-size.mjs`）。\
                 **这不代表整支笔刷不可用** ✗：同一支笔在**更长路径**上通常能落墨 \
                 （本次 {n} 个点、路径总长 {path_len:.1}px）。\
                 **怎么改（按**本笔的真实比值**排序，不是一律先加大 size）**：{advice}\
                 注：`dabs_per_basic_radius=0` **不是**原因 —— `stroke.rs` 把间距钳在下限 1.0，不会趋于无穷。"
            )
        } else {
            let n = points.len();
            let path_len: f64 = points
                .windows(2)
                .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
                .sum();
            match size {
                Some(sz) => format!(
                    "size 已经是 {sz}px ⇒ 问题不在缺参数，而在**路径撑不满 dab 间距**：\
                     本笔 {n} 个点、路径总长 {:.0}px；dab 间距随 size 增大 \
                     （≈ 笔刷半径 / dabs_per_basic_radius）⇒ 两条出路：\
                     ① 加长路径 / 加密点数（让总长达到间距的数倍）；\
                     ② 减小 size 或换 dab 更密的笔刷 ✓",
                    path_len.max(0.0)
                ),
                None => "试试给 size，或换一支笔刷 ✓".to_owned(),
            }
        };
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("这一笔没落下任何像素 ⇒ 笔刷「{name}」{hint}")
        ));
    }
    Ok(BrushPaint {
        name,
        x0: region.x0,
        y0: region.y0,
        width: region.width,
        height: region.height,
        rgba,
        steps,
        painted,
        max_delta,
        delta_distribution,
        fed_base: reads_canvas,
        short_stroke_hint,
        is_erase,
        brush_params_report,
    })
}

/// B-01: 喂底图时若笔触包围盒超出画布四边，对超出画布的 apron 区域按最近边界像素做 clamp 复制填充，
/// 防止涂抹笔刷（`smudge > 0`）在四边采样到画布外零 Alpha 虚空而产生亮白光晕。
/// 写回文档时仍只读取 `seed_region`（画布内精确裁剪区），不会把 apron 像素写进图层。
pub(super) fn feed_base_edge_clamped(
    surface: &mut hokusai::tile_mem::MemSurface,
    seed_region: PaintRegion,
    unclamped_region: PaintRegion,
    base: &[u8],
) -> bool {
    const MAX_EDGE_PAD: usize = 256;
    if seed_region.width == 0 || seed_region.height == 0 {
        return false;
    }
    let pad_left = (seed_region.x0 - unclamped_region.x0)
        .max(0)
        .min(MAX_EDGE_PAD as i32) as usize;
    let pad_top = (seed_region.y0 - unclamped_region.y0)
        .max(0)
        .min(MAX_EDGE_PAD as i32) as usize;
    let seed_x1 = seed_region.x0 + seed_region.width as i32;
    let seed_y1 = seed_region.y0 + seed_region.height as i32;
    let unc_x1 = unclamped_region.x0 + unclamped_region.width as i32;
    let unc_y1 = unclamped_region.y0 + unclamped_region.height as i32;
    let pad_right = (unc_x1 - seed_x1).max(0).min(MAX_EDGE_PAD as i32) as usize;
    let pad_bottom = (unc_y1 - seed_y1).max(0).min(MAX_EDGE_PAD as i32) as usize;

    if pad_left == 0 && pad_top == 0 && pad_right == 0 && pad_bottom == 0 {
        return yanshi_render::brush::feed_base(
            surface,
            seed_region.x0,
            seed_region.y0,
            seed_region.width as i32,
            seed_region.height as i32,
            base,
        );
    }

    let src_w = seed_region.width;
    let src_h = seed_region.height;
    let dst_w = src_w + pad_left + pad_right;
    let dst_h = src_h + pad_top + pad_bottom;
    let mut padded = vec![0u8; dst_w * dst_h * 4];
    for dy in 0..dst_h {
        let sy = dy.saturating_sub(pad_top).min(src_h - 1);
        let src_row = sy * src_w * 4;
        let dst_row = dy * dst_w * 4;
        // Left apron: replicate leftmost pixel of src_row
        if pad_left > 0 {
            let left_px = &base[src_row..src_row + 4];
            for dx in 0..pad_left {
                let off = dst_row + dx * 4;
                padded[off..off + 4].copy_from_slice(left_px);
            }
        }
        // Interior: bulk memcpy of src_row
        let mid_start = dst_row + pad_left * 4;
        padded[mid_start..mid_start + src_w * 4]
            .copy_from_slice(&base[src_row..src_row + src_w * 4]);
        // Right apron: replicate rightmost pixel of src_row
        if pad_right > 0 {
            let right_px = &base[src_row + (src_w - 1) * 4..src_row + src_w * 4];
            for dx in (pad_left + src_w)..dst_w {
                let off = dst_row + dx * 4;
                padded[off..off + 4].copy_from_slice(right_px);
            }
        }
    }
    yanshi_render::brush::feed_base(
        surface,
        seed_region.x0 - pad_left as i32,
        seed_region.y0 - pad_top as i32,
        dst_w as i32,
        dst_h as i32,
        &padded,
    )
}

pub(super) fn apply_brush_style(
    mut points: Vec<(f64, f64, f64)>,
    args: &Value,
) -> Result<Vec<(f64, f64, f64)>> {
    let Some(style) = optional_str(args, "style") else {
        return Ok(points);
    };
    match style.as_str() {
        "confident" => {
            let last = points.len().max(2) - 1;
            for (index, point) in points.iter_mut().enumerate() {
                let t = index as f64 / last as f64;
                point.2 = (point.2 * (1.15 - 0.60 * t)).clamp(0.0, 1.0);
            }
            Ok(points)
        }
        "sketchy" => {
            let mut state = 0x5DEE_CE66_D000_0000_u64 ^ (points.len() as u64);
            for point in points.iter_mut() {
                let jitter_x = (scatter_next(&mut state) - 0.5) * 2.5;
                let jitter_y = (scatter_next(&mut state) - 0.5) * 2.5;
                point.0 += jitter_x;
                point.1 += jitter_y;
                point.2 = (point.2 * (0.55 + 0.50 * scatter_next(&mut state))).clamp(0.0, 1.0);
            }
            Ok(points)
        }
        other => Err(crate::tools::err_detail!(
            InvalidArgument,
            format!("未知笔触风格 {other} ⇒ 可用：confident / sketchy（不给 = 原样 ✓）")
        )),
    }
}

// ---------------------------------------------------------------------------
// GAP-02: pickup_color & depletion helpers
// ---------------------------------------------------------------------------

fn parse_simple_srgb_rgb(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<[f64; 3]> {
    if let Some(hex) = value.as_str() {
        let s = hex.trim().trim_start_matches('#');
        if s.len() == 6 || s.len() == 8 {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            return Some([f64::from(r), f64::from(g), f64::from(b)]);
        }
        return None;
    }
    if let Some(obj) = value.as_object() {
        let r = obj.get("r")?.as_f64()?.clamp(0.0, 255.0);
        let g = obj.get("g")?.as_f64()?.clamp(0.0, 255.0);
        let b = obj.get("b")?.as_f64()?.clamp(0.0, 255.0);
        return Some([r, g, b]);
    }
    let arr = value.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    let r = arr[0].as_f64()?;
    let g = arr[1].as_f64()?;
    let b = arr[2].as_f64()?;
    let is_bytes =
        space != Some(yanshi_render::color::ColorSpace::Linear) && (r > 1.0 || g > 1.0 || b > 1.0);
    if is_bytes {
        Some([
            r.clamp(0.0, 255.0),
            g.clamp(0.0, 255.0),
            b.clamp(0.0, 255.0),
        ])
    } else {
        Some([
            (r.clamp(0.0, 1.0) * 255.0),
            (g.clamp(0.0, 1.0) * 255.0),
            (b.clamp(0.0, 1.0) * 255.0),
        ])
    }
}

fn sample_pickup_color_override(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    seg_points: &[(f64, f64, f64)],
    size: Option<f64>,
    color_arg: Option<&Value>,
    color_space: Option<yanshi_render::color::ColorSpace>,
    pickup_strength: f64,
) -> Option<Value> {
    let base_rgb = color_arg.and_then(|v| parse_simple_srgb_rgb(v, color_space))?;
    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|doc| (doc.state().width as i32, doc.state().height as i32))
        .unwrap_or((0, 0));
    if doc_w <= 0 || doc_h <= 0 {
        return None;
    }
    let radius = (size.unwrap_or(16.0) * 0.35).clamp(4.0, 24.0).round() as i32;
    let probe_indices = [0usize, seg_points.len() / 2];
    for idx in probe_indices {
        let Some(&(px, py, _)) = seg_points.get(idx) else {
            continue;
        };
        let cx = px.round() as i32;
        let cy = py.round() as i32;
        let x0 = (cx - radius).clamp(0, doc_w - 1);
        let y0 = (cy - radius).clamp(0, doc_h - 1);
        let x1 = (cx + radius + 1).clamp(x0 + 1, doc_w);
        let y1 = (cy + radius + 1).clamp(y0 + 1, doc_h);
        let bbox = yanshi_core::Bbox::new(
            f64::from(x0),
            f64::from(y0),
            f64::from(x1 - x0),
            f64::from(y1 - y0),
        );
        let Ok((_, _, sample)) =
            ctx.workspace
                .render_region_layer_rgba(&ctx.doc_id, bbox, layer_id)
        else {
            continue;
        };
        let doc_bg = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|doc| {
                let bg = &doc.state().background;
                [
                    bg.get("r")
                        .and_then(Value::as_f64)
                        .unwrap_or(255.0)
                        .clamp(0.0, 255.0),
                    bg.get("g")
                        .and_then(Value::as_f64)
                        .unwrap_or(255.0)
                        .clamp(0.0, 255.0),
                    bg.get("b")
                        .and_then(Value::as_f64)
                        .unwrap_or(255.0)
                        .clamp(0.0, 255.0),
                ]
            })
            .unwrap_or([255.0, 255.0, 255.0]);
        let mut r_sum = 0.0_f64;
        let mut g_sum = 0.0_f64;
        let mut b_sum = 0.0_f64;
        let mut w_sum = 0.0_f64;
        for chunk in sample.chunks_exact(4) {
            if chunk[3] > 13 {
                let a = (f64::from(chunk[3]) / 255.0).clamp(0.0, 1.0);
                // P1-1: alpha < 1.0 先与文档底色合成再采样，彻底避免预乘白边与溢色
                let cr = f64::from(chunk[0]) * a + doc_bg[0] * (1.0 - a);
                let cg = f64::from(chunk[1]) * a + doc_bg[1] * (1.0 - a);
                let cb = f64::from(chunk[2]) * a + doc_bg[2] * (1.0 - a);
                r_sum += cr * a;
                g_sum += cg * a;
                b_sum += cb * a;
                w_sum += a;
            }
        }
        if w_sum > 0.0 {
            let sr = r_sum / w_sum;
            let sg = g_sum / w_sum;
            let sb = b_sum / w_sum;
            let t = pickup_strength.clamp(0.0, 1.0);
            let br = (base_rgb[0] * (1.0 - t) + sr * t).round().clamp(0.0, 255.0) as u8;
            let bg = (base_rgb[1] * (1.0 - t) + sg * t).round().clamp(0.0, 255.0) as u8;
            let bb = (base_rgb[2] * (1.0 - t) + sb * t).round().clamp(0.0, 255.0) as u8;
            return Some(json!({"r": br, "g": bg, "b": bb}));
        }
    }
    None
}

fn tooth_hash2d(x: i32, y: i32, seed: u64) -> f64 {
    let mut h = (x as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (y as i64 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
        ^ seed.wrapping_mul(0x94d0_49bb_1331_11eb);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    (h & 0x00ff_ffff) as f64 / 16_777_215.0
}

fn value_noise_2d(x: f64, y: f64, seed: u64) -> f64 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let xf = x - f64::from(xi);
    let yf = y - f64::from(yi);
    let u = xf * xf * (3.0 - 2.0 * xf);
    let v = yf * yf * (3.0 - 2.0 * yf);
    let n00 = tooth_hash2d(xi, yi, seed);
    let n10 = tooth_hash2d(xi + 1, yi, seed);
    let n01 = tooth_hash2d(xi, yi + 1, seed);
    let n11 = tooth_hash2d(xi + 1, yi + 1, seed);
    let nx0 = n00 + (n10 - n00) * u;
    let nx1 = n01 + (n11 - n01) * u;
    nx0 + (nx1 - nx0) * v
}

#[allow(clippy::too_many_arguments)]
fn apply_stroke_depletion_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    seg_points: &[(f64, f64, f64)],
    depletion: f64,
    seed: u64,
) {
    // Build up to 32 uniformly sampled polyline stations with normalized arc-length t in [0, 1].
    let mut cum = Vec::with_capacity(seg_points.len());
    let mut total_len = 0.0_f64;
    cum.push(0.0_f64);
    for pair in seg_points.windows(2) {
        let dx = pair[1].0 - pair[0].0;
        let dy = pair[1].1 - pair[0].1;
        total_len += (dx * dx + dy * dy).sqrt();
        cum.push(total_len);
    }
    if total_len < 1.0 {
        return;
    }
    let max_samples = 32usize;
    let mut stations: Vec<(f64, f64, f64)> = Vec::with_capacity(max_samples);
    if seg_points.len() <= max_samples {
        for (p, &d) in seg_points.iter().zip(cum.iter()) {
            stations.push((p.0, p.1, (d / total_len).clamp(0.0, 1.0)));
        }
    } else {
        for k in 0..max_samples {
            let idx = k * (seg_points.len() - 1) / (max_samples - 1);
            let p = seg_points[idx];
            stations.push((p.0, p.1, (cum[idx] / total_len).clamp(0.0, 1.0)));
        }
    }
    for sy in 0..height {
        let doc_y = f64::from(y0 + sy as i32);
        let doc_yi = y0 + sy as i32;
        for sx in 0..width {
            let dst_i = (sy * width + sx) * 4;
            let a = rgba[dst_i + 3];
            if a == 0 {
                continue;
            }
            let doc_x = f64::from(x0 + sx as i32);
            let mut best_dist = f64::INFINITY;
            let mut best_t = 0.0_f64;
            for &(px, py, t) in &stations {
                let d2 = (doc_x - px) * (doc_x - px) + (doc_y - py) * (doc_y - py);
                if d2 < best_dist {
                    best_dist = d2;
                    best_t = t;
                }
            }
            let fade = (1.0 - depletion * best_t.powf(1.25) * 0.88).clamp(0.06, 1.0);
            let breakup = if depletion > 0.2 && best_t > 0.35 {
                let h = tooth_hash2d(x0 + sx as i32, doc_yi, seed ^ 0x517c_c1b7);
                let dry = ((best_t - 0.35) / 0.65) * depletion * 0.55;
                if h < dry {
                    (h / dry.max(1e-6)).clamp(0.12, 1.0)
                } else {
                    1.0
                }
            } else {
                1.0
            };
            let new_a = (f64::from(a) * fade * breakup).round().clamp(0.0, 255.0) as u8;
            rgba[dst_i + 3] = new_a;
            if new_a == 0 {
                rgba[dst_i] = 0;
                rgba[dst_i + 1] = 0;
                rgba[dst_i + 2] = 0;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// GAP-05: canvas_tooth_map heightmap modulation
// ---------------------------------------------------------------------------

struct CanvasToothConfig {
    preset: String,
    strength: f64,
    scale: f64,
    seed: u64,
}

fn parse_canvas_tooth_config(value: Option<&Value>) -> Result<Option<CanvasToothConfig>> {
    let Some(val) = value else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let (preset, strength, scale, seed) = if let Some(s) = val.as_str() {
        (s.to_owned(), 0.45_f64, 1.0_f64, 0_u64)
    } else if let Some(obj) = val.as_object() {
        let preset = obj
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or("cold_press")
            .to_owned();
        let strength = obj
            .get("strength")
            .and_then(Value::as_f64)
            .unwrap_or(0.45)
            .clamp(0.0, 1.0);
        let scale = obj
            .get("scale")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            .clamp(0.25, 4.0);
        let seed = obj.get("seed").and_then(Value::as_u64).unwrap_or(0);
        (preset, strength, scale, seed)
    } else {
        crate::tools::bail_invalid!(
            "canvas_tooth_map 须为预设名（none/cold_press/hot_press/linen/xuan_paper/rough）或对象 {{preset, strength, scale, seed}}"
        );
    };
    if preset == "none" {
        return Ok(None);
    }
    if !matches!(
        preset.as_str(),
        "cold_press" | "hot_press" | "linen" | "xuan_paper" | "rough"
    ) {
        crate::tools::bail_invalid!(
            "未知 canvas_tooth_map 预设「{preset}」⇒ 可用：none / cold_press / hot_press / linen / xuan_paper / rough"
        );
    }
    Ok(Some(CanvasToothConfig {
        preset,
        strength,
        scale,
        seed,
    }))
}

fn sample_canvas_tooth_height(doc_x: i32, doc_y: i32, cfg: &CanvasToothConfig) -> f64 {
    let x = f64::from(doc_x) / cfg.scale;
    let y = f64::from(doc_y) / cfg.scale;
    match cfg.preset.as_str() {
        "hot_press" => {
            let n1 = value_noise_2d(x * 0.25, y * 0.25, cfg.seed);
            let n2 = value_noise_2d(x * 0.7, y * 0.7, cfg.seed ^ 0x1111);
            (0.6 * n1 + 0.4 * n2).clamp(0.0, 1.0)
        }
        "linen" => {
            let warp = (x * std::f64::consts::PI / 3.5).sin() * 0.5 + 0.5;
            let weft = (y * std::f64::consts::PI / 3.5).sin() * 0.5 + 0.5;
            let weave = 0.5 * warp + 0.5 * weft;
            let micro = value_noise_2d(x * 0.35, y * 0.35, cfg.seed ^ 0x2222);
            (0.7 * weave + 0.3 * micro).clamp(0.0, 1.0)
        }
        "xuan_paper" => {
            let fiber_h = value_noise_2d(x * 0.08, y * 0.45, cfg.seed ^ 0x3333);
            let fiber_v = value_noise_2d(x * 0.45, y * 0.08, cfg.seed ^ 0x4444);
            let grain = value_noise_2d(x * 0.2, y * 0.2, cfg.seed ^ 0x5555);
            (0.35 * fiber_h + 0.35 * fiber_v + 0.30 * grain).clamp(0.0, 1.0)
        }
        "rough" => {
            let coarse = value_noise_2d(x * 0.09, y * 0.09, cfg.seed ^ 0x6666);
            let fine = value_noise_2d(x * 0.35, y * 0.35, cfg.seed ^ 0x7777);
            let v = (0.65 * coarse + 0.35 * fine).clamp(0.0, 1.0);
            // Higher contrast valleys for charcoal/drybrush tooth
            (v * v * (3.0 - 2.0 * v)).clamp(0.0, 1.0)
        }
        _ => {
            // cold_press
            let mid = value_noise_2d(x * 0.14, y * 0.14, cfg.seed ^ 0x8888);
            let fine = value_noise_2d(x * 0.42, y * 0.42, cfg.seed ^ 0x9999);
            (0.6 * mid + 0.4 * fine).clamp(0.0, 1.0)
        }
    }
}

fn apply_canvas_tooth_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    cfg: &CanvasToothConfig,
) {
    for sy in 0..height {
        let doc_y = y0 + sy as i32;
        for sx in 0..width {
            let dst_i = (sy * width + sx) * 4;
            let a = rgba[dst_i + 3];
            if a == 0 {
                continue;
            }
            let h = sample_canvas_tooth_height(x0 + sx as i32, doc_y, cfg);
            let alpha_norm = f64::from(a) / 255.0;
            let deposit =
                (1.0 - cfg.strength * (1.0 - h) * (1.0 - 0.50 * alpha_norm)).clamp(0.0, 1.0);
            let new_a = (f64::from(a) * deposit).round().clamp(0.0, 255.0) as u8;
            rgba[dst_i + 3] = new_a;
            if new_a == 0 {
                rgba[dst_i] = 0;
                rgba[dst_i + 1] = 0;
                rgba[dst_i + 2] = 0;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// GAP-01: hatch_region — 原生排线/交叉排线区域填充（生成原子 brush_stroke）
// ---------------------------------------------------------------------------

fn hatch_prng_next(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    let x = (*state >> 11) as f64;
    x / ((1u64 << 53) as f64)
}

fn parse_hatch_polygon(args: &Value) -> Result<Vec<(f64, f64)>> {
    if let Some(poly) = args.get("polygon").and_then(Value::as_array) {
        let mut pts = Vec::with_capacity(poly.len());
        for item in poly {
            let pair = item.as_array().ok_or_else(|| {
                crate::tools::err_detail!(InvalidArgument, "polygon 每个顶点必须是 [x, y] 数组")
            })?;
            if pair.len() < 2 {
                crate::tools::bail_invalid!("polygon 每个顶点至少包含 [x, y]");
            }
            let x = pair[0].as_f64().ok_or_else(|| {
                crate::tools::err_detail!(InvalidArgument, "polygon 顶点 x 必须是数字")
            })?;
            let y = pair[1].as_f64().ok_or_else(|| {
                crate::tools::err_detail!(InvalidArgument, "polygon 顶点 y 必须是数字")
            })?;
            pts.push((x, y));
        }
        if pts.len() < 3 {
            crate::tools::bail_invalid!("polygon 至少需要 3 个顶点");
        }
        return Ok(pts);
    }
    if let Some(reg_val) = args.get("region") {
        let (x, y, w, h) = if let Some(arr) = reg_val.as_array() {
            (
                arr.first().and_then(Value::as_f64).unwrap_or(0.0),
                arr.get(1).and_then(Value::as_f64).unwrap_or(0.0),
                arr.get(2).and_then(Value::as_f64).unwrap_or(0.0),
                arr.get(3).and_then(Value::as_f64).unwrap_or(0.0),
            )
        } else if let Some(reg) = reg_val.as_object() {
            (
                reg.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                reg.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                reg.get("w")
                    .or_else(|| reg.get("width"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                reg.get("h")
                    .or_else(|| reg.get("height"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            )
        } else {
            crate::tools::bail_invalid!("region 须为 {{x, y, w, h}} 或 [x, y, w, h]");
        };
        if w <= 1.0 || h <= 1.0 {
            crate::tools::bail_invalid!("region 的 w 与 h 必须 > 1");
        }
        return Ok(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]);
    }
    crate::tools::bail_invalid!(
        "hatch_region 必须提供 polygon（[[x,y],...]）或 region（{{x,y,w,h}}）之一"
    );
}

pub(super) fn write_hatch_region(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id =
        require_str(args, "layer_id").map_err(|error| missing_layer_id_with_layers(ctx, error))?;
    let brush = require_str(args, "brush")?;
    let polygon = parse_hatch_polygon(args)?;
    let cunfa_defaults = match optional_str(args, "cunfa") {
        Some(name) => Some(resolve_cunfa_defaults(&name)?),
        None => None,
    };
    let angle_deg = args
        .get("angle_deg")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| cunfa_defaults.as_ref().map(|c| c.angle_deg).unwrap_or(45.0));
    let cross_angle_deg = args
        .get("cross_angle_deg")
        .and_then(Value::as_f64)
        .or_else(|| cunfa_defaults.as_ref().and_then(|c| c.cross_angle_deg));
    let spacing = args
        .get("spacing")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| cunfa_defaults.as_ref().map(|c| c.spacing).unwrap_or(12.0))
        .clamp(2.0, 512.0);
    let pressure = args
        .get("pressure")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| cunfa_defaults.as_ref().map(|c| c.pressure).unwrap_or(0.75))
        .clamp(0.1, 1.0);
    let jitter = args
        .get("jitter")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| cunfa_defaults.as_ref().map(|c| c.jitter).unwrap_or(0.15))
        .clamp(0.0, 1.0);
    let wrist_arc = args
        .get("wrist_arc")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| cunfa_defaults.as_ref().map(|c| c.wrist_arc).unwrap_or(0.08))
        .clamp(-0.5, 0.5);
    let max_strokes = args
        .get("max_strokes")
        .and_then(Value::as_u64)
        .unwrap_or(400)
        .clamp(1, 2000) as usize;
    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(0);
    let group_id = optional_str(args, "group_id")
        .unwrap_or_else(|| format!("hatch_{}", yanshi_core::Ulid::new().encode()));
    let label = optional_str(args, "label");
    let wait_for_render = optional_bool(args, "wait_for_render").unwrap_or(false);

    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|doc| (doc.state().width as f64, doc.state().height as f64))
        .unwrap_or((4096.0, 4096.0));

    let mut passes = vec![angle_deg];
    if let Some(cross) = cross_angle_deg {
        passes.push(cross);
    }

    let mut rng_state = seed ^ 0xa076_1d64_78bd_642f;
    let mut atom_ids: Vec<String> = Vec::new();
    let mut strokes_generated = 0usize;
    let mut strokes_succeeded = 0usize;
    let mut strokes_failed = 0usize;
    let mut total_ink_footprint_pixels = 0u64;

    'outer: for &pass_deg in &passes {
        let theta = pass_deg.to_radians();
        let (ux, uy) = (theta.cos(), theta.sin());
        let (vx, vy) = (-theta.sin(), theta.cos());

        let mut v_min = f64::INFINITY;
        let mut v_max = f64::NEG_INFINITY;
        for &(px, py) in &polygon {
            let v = px * vx + py * vy;
            v_min = v_min.min(v);
            v_max = v_max.max(v);
        }
        if !v_min.is_finite() || !v_max.is_finite() || v_max - v_min < 1.0 {
            continue;
        }

        let mut v_cur = v_min + spacing * 0.5;
        while v_cur < v_max {
            let mut intersections: Vec<f64> = Vec::new();
            let n = polygon.len();
            for i in 0..n {
                let (x1, y1) = polygon[i];
                let (x2, y2) = polygon[(i + 1) % n];
                let v1 = x1 * vx + y1 * vy;
                let v2 = x2 * vx + y2 * vy;
                if (v1 <= v_cur && v2 > v_cur) || (v2 <= v_cur && v1 > v_cur) {
                    let t = (v_cur - v1) / (v2 - v1);
                    let ix = x1 + t * (x2 - x1);
                    let iy = y1 + t * (y2 - y1);
                    intersections.push(ix * ux + iy * uy);
                }
            }
            intersections.sort_by(|a, b| a.total_cmp(b));

            for pair in intersections.chunks_exact(2) {
                if strokes_generated >= max_strokes {
                    break 'outer;
                }
                let u0 = pair[0];
                let u1 = pair[1];
                let seg_len = u1 - u0;
                if seg_len < 3.0 {
                    continue;
                }
                let r_end0 =
                    (hatch_prng_next(&mut rng_state) - 0.5) * 2.0 * jitter * spacing * 0.35;
                let r_end1 =
                    (hatch_prng_next(&mut rng_state) - 0.5) * 2.0 * jitter * spacing * 0.35;
                let r_ang = (hatch_prng_next(&mut rng_state) - 0.5) * 2.0 * jitter * 0.08;
                let arc_px = wrist_arc * seg_len.min(320.0) * 0.18;

                let u_start = u0 + r_end0;
                let u_end = u1 + r_end1;
                let mut stroke_pts: Vec<Value> = Vec::with_capacity(5);
                let weights = [0.30_f64, 0.85, 1.0, 0.85, 0.30];
                for (k, &pw) in weights.iter().enumerate() {
                    let t = k as f64 / 4.0;
                    let u_val = u_start + (u_end - u_start) * t;
                    let bend = 4.0 * t * (1.0 - t) * arc_px + (t - 0.5) * seg_len * r_ang;
                    let v_val = v_cur + bend;
                    let x = (u_val * ux + v_val * vx).clamp(1.0, (doc_w - 1.0).max(1.0));
                    let y = (u_val * uy + v_val * vy).clamp(1.0, (doc_h - 1.0).max(1.0));
                    let p = (pressure * pw).clamp(0.08, 1.0);
                    if let Some((tx, ty)) = cunfa_defaults.as_ref().and_then(|c| c.tilt) {
                        stroke_pts.push(json!([x, y, p, tx, ty]));
                    } else {
                        stroke_pts.push(json!([x, y, p]));
                    }
                }

                let mut stroke_args = json!({
                    "layer_id": layer_id,
                    "brush": brush,
                    "points": stroke_pts,
                    "group_id": group_id,
                    "preview": false,
                    "wait_for_render": wait_for_render,
                    "min_dab_guarantee": true,
                    "seed": seed.wrapping_add(strokes_generated as u64),
                });
                if let Some(obj) = stroke_args.as_object_mut() {
                    for passthrough in [
                        "size",
                        "color",
                        "color_to",
                        "color_space",
                        "color_mixing",
                        "opacity",
                        "hardness",
                        "depletion",
                        "pickup_color",
                        "canvas_tooth_map",
                        "protect_highlights",
                        "protect_highlights_scope",
                        "brush_params",
                        "override_mode",
                        "clip_to_selection",
                        "ink_load",
                        "color_gradient",
                        "ink_tone",
                        "wet_ink",
                        "paper_type",
                        "po_mo",
                        "bristle_split",
                        "calligraphy",
                    ] {
                        if let Some(val) = args.get(passthrough) {
                            obj.insert(passthrough.to_owned(), val.clone());
                        }
                    }
                    if args.get("depletion").is_none() {
                        if let Some(ref cf) = cunfa_defaults {
                            obj.insert("depletion".to_owned(), json!(cf.depletion));
                        }
                    }
                    if let Some(ref lbl) = label {
                        obj.insert("label".to_owned(), json!(lbl));
                    }
                }
                strokes_generated += 1;
                match write_brush_stroke(ctx, &stroke_args) {
                    Ok(res) => {
                        strokes_succeeded += 1;
                        if let Some(aid) = res.get("atom_id").and_then(Value::as_str) {
                            atom_ids.push(aid.to_owned());
                        }
                        if let Some(fp) = res.get("ink_footprint_pixels").and_then(Value::as_u64) {
                            total_ink_footprint_pixels =
                                total_ink_footprint_pixels.saturating_add(fp);
                        }
                    }
                    Err(_) => {
                        strokes_failed += 1;
                    }
                }
            }

            let step_jitter = 1.0 + (hatch_prng_next(&mut rng_state) - 0.5) * jitter * 0.45;
            v_cur += (spacing * step_jitter).max(2.0);
        }
    }

    Ok(json!({
        "ok": strokes_failed == 0,
        "tool": "hatch_region",
        "group_id": group_id,
        "passes": passes.len(),
        "strokes_generated": strokes_generated,
        "strokes_succeeded": strokes_succeeded,
        "strokes_failed": strokes_failed,
        "atom_ids": atom_ids,
        "total_ink_footprint_pixels": total_ink_footprint_pixels,
    }))
}
