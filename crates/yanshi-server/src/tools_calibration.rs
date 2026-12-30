//! 启发式笔刷校准与参考图分区域反推工具（`calibrate_brush` / `invert_reference_brushes`）。
//!
//! 统一驱动 `yanshi-core::calibration` 通用求解器，覆盖全部连续物理媒介：
//! - `chinese_ink`（水墨国画：单笔/3笔联合反推 + 3层积墨/破墨交替反推）
//! - `watercolor` / `oil` / `pencil` / `marker`（直连 `yanshi-medium-host` 真实插件）

use std::time::Instant;

use serde_json::{json, Value};
use yanshi_core::calibration::{CalibrationConfig, ParamBound};
use yanshi_core::{Bbox, Result};
use yanshi_ink_physics::calibration::{
    calibrate_ink_brush, invert_ink_3layer, invert_km8_pigment_recipe,
    optimize_calligraphy_layout, simulate_ink_3layer_field, simulate_ink_stroke_field,
    InkBrushParams, InkTargetStyle, SandboxStrokeKind, KM8_PIGMENT_NAMES,
};
use yanshi_medium_host::calibration::{
    calibrate_medium_brush, default_calibration_strokes, invert_medium_layers, medium_param_bounds,
    render_medium_patch,
};
use yanshi_medium_host::StrokeSettings;

use super::{parse_bbox, require_array, require_str, ToolContext};

/// 将 RGBA 区域下采样为 `dst_w × dst_h` 图像与单通道墨量场（用于快速启发式试笔）。
fn downsample_rgba_and_ink(
    src_rgba: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> (Vec<u8>, Vec<f32>, [u8; 4], [f32; 4]) {
    let mut out_rgba = vec![0u8; dst_w * dst_h * 4];
    let mut luma_vals = Vec::with_capacity(dst_w * dst_h);

    for dy in 0..dst_h {
        let sy = ((dy * src_h) / dst_h.max(1)).min(src_h.saturating_sub(1));
        for dx in 0..dst_w {
            let sx = ((dx * src_w) / dst_w.max(1)).min(src_w.saturating_sub(1));
            let si = (sy * src_w + sx) * 4;
            let di = (dy * dst_w + dx) * 4;
            let px = [
                src_rgba.get(si).copied().unwrap_or(245),
                src_rgba.get(si + 1).copied().unwrap_or(240),
                src_rgba.get(si + 2).copied().unwrap_or(228),
                src_rgba.get(si + 3).copied().unwrap_or(255),
            ];
            out_rgba[di..di + 4].copy_from_slice(&px);
            let lum = 0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]);
            luma_vals.push((lum, px));
        }
    }

    // Estimate paper background (92nd percentile brightest) and dominant pigment color (10th percentile darkest)
    luma_vals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let n = luma_vals.len().max(1);
    let bg_px = luma_vals[(n - 1) * 92 / 100].1;
    let paper_lum = luma_vals[(n - 1) * 92 / 100].0.max(20.0);
    let tip_px = luma_vals[(n - 1) * 10 / 100].1;
    let tip_color = [
        f32::from(tip_px[0]) / 255.0,
        f32::from(tip_px[1]) / 255.0,
        f32::from(tip_px[2]) / 255.0,
        0.92,
    ];

    let mut ink_field = Vec::with_capacity(dst_w * dst_h);
    for px in out_rgba.chunks_exact(4) {
        let lum = 0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]);
        let a = f32::from(px[3]) / 255.0;
        let density = ((paper_lum - lum) / paper_lum).clamp(0.0, 1.0) * a;
        ink_field.push(density);
    }

    (out_rgba, ink_field, bg_px, tip_color)
}

fn parse_optional_rgba(args: &Value) -> Option<[f32; 4]> {
    let arr = args.get("color")?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    let mut vals = [0.0f32; 4];
    for (i, v) in arr.iter().take(4).enumerate() {
        vals[i] = v.as_f64()? as f32;
    }
    vals[3] = arr.get(3).and_then(Value::as_f64).unwrap_or(0.92) as f32;
    if vals[0] > 1.0 || vals[1] > 1.0 || vals[2] > 1.0 {
        vals[0] /= 255.0;
        vals[1] /= 255.0;
        vals[2] /= 255.0;
        if vals[3] > 1.0 {
            vals[3] /= 255.0;
        }
    }
    Some([
        vals[0].clamp(0.0, 1.0),
        vals[1].clamp(0.0, 1.0),
        vals[2].clamp(0.0, 1.0),
        vals[3].clamp(0.05, 1.0),
    ])
}

fn medium_preset_settings(medium: &str, style: &str, color: [f32; 4]) -> StrokeSettings {
    match (medium, style) {
        ("watercolor", "wet_wash" | "misty_distant") => StrokeSettings {
            size: 24.0,
            color,
            load: 0.36,
            wetness: 0.88,
            texture: 0.35,
            point_colors: None,
        },
        ("watercolor", _) => StrokeSettings {
            size: 14.0,
            color,
            load: 0.68,
            wetness: 0.58,
            texture: 0.48,
            point_colors: None,
        },
        ("oil", "heavy_impasto" | "wet_wash") => StrokeSettings {
            size: 20.0,
            color,
            load: 0.92,
            wetness: 0.32,
            texture: 0.82,
            point_colors: None,
        },
        ("oil", _) => StrokeSettings {
            size: 12.0,
            color,
            load: 0.78,
            wetness: 0.45,
            texture: 0.52,
            point_colors: None,
        },
        ("pencil", _) => StrokeSettings {
            size: 7.0,
            color,
            load: 0.72,
            wetness: 0.08,
            texture: 0.78,
            point_colors: None,
        },
        _ => StrokeSettings {
            size: 14.0,
            color,
            load: 0.78,
            wetness: 0.30,
            texture: 0.14,
            point_colors: None,
        },
    }
}

/// `calibrate_brush`：落笔前在局部小沙盒自动试笔校准笔刷参数（支持水墨/水彩/油画/铅笔/马克笔，含多笔联合与 3 层叠墨）。
pub(super) fn read_calibrate_brush(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let t0 = Instant::now();
    let medium_owned = require_str(args, "medium")?;
    let medium = medium_owned.as_str();
    let target_style = args
        .get("target_style")
        .and_then(Value::as_str)
        .unwrap_or("feibai_dry");
    let multi_stroke = args
        .get("multi_stroke")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let layers = args
        .get("layers")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 3) as usize;
    let trials = args
        .get("trials")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(24, 400) as usize;
    let seed = args
        .get("seed")
        .and_then(Value::as_u64)
        .unwrap_or(2026_1230);
    let recipe_name = args
        .get("recipe_name")
        .and_then(Value::as_str)
        .unwrap_or(target_style);
    let target_canvas_px = args
        .get("target_canvas_px")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(64, 8192) as u32);

    let (w, h) = (64usize, 64usize);

    // Optional canvas region crop as live target
    let region_sample = if let Some(reg_val) = args.get("region").filter(|v| !v.is_null()) {
        let bbox: Bbox = parse_bbox(reg_val)?;
        let (rw, rh, pixels) = ctx.workspace.render_region_raw(&ctx.doc_id, bbox)?;
        if pixels.is_empty() || rw == 0 || rh == 0 {
            return Err(crate::tools::err_detail!(
                PreconditionFailed,
                "指定的 region 区域没有可校准的像素".to_string()
            ));
        }
        Some(downsample_rgba_and_ink(&pixels, rw as usize, rh as usize, w, h))
    } else {
        None
    };

    if medium == "chinese_ink" {
        if layers == 3 {
            let gt_comp = if let Some((_, ref field, _, _)) = region_sample {
                field.clone()
            } else {
                let gt15 = [
                    0.30, 0.80, 0.08, 16.0, 0.30,
                    0.66, 0.56, 0.22, 12.0, 0.45,
                    0.94, 0.10, 0.72, 9.0, 0.78,
                ];
                simulate_ink_3layer_field(w, h, &gt15)
            };
            let per_layer = (trials / 3).clamp(32, 90);
            let (layer_params, score, used) = invert_ink_3layer(&gt_comp, w, h, 2, per_layer, seed);
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            return Ok(json!({
                "ok": true,
                "medium": "chinese_ink",
                "mode": "3layer_alternating",
                "score": (score * 10.0).round() / 10.0,
                "trials_used": used,
                "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
                "layers_recipes": layer_params,
            }));
        }

        let cfg = CalibrationConfig {
            trials,
            lhs_samples: 0,
            generations: 5,
            seed,
        };
        let out = if let Some((_, ref field, _, _)) = region_sample {
            calibrate_ink_brush(field, None, w, h, recipe_name, cfg)
        } else {
            let style = InkTargetStyle::parse(target_style).unwrap_or(InkTargetStyle::FeibaiDry);
            let gt_bp = InkBrushParams::from_slice(&style.reference_params());
            let gt1 = simulate_ink_stroke_field(w, h, SandboxStrokeKind::OrchidSweep, gt_bp, 1.0, 1.0);
            if multi_stroke {
                let gt2 = simulate_ink_stroke_field(w, h, SandboxStrokeKind::HeavyHook, gt_bp, 0.75, 1.15);
                let gt3 = simulate_ink_stroke_field(w, h, SandboxStrokeKind::ThinBamboo, gt_bp, 1.15, 0.75);
                calibrate_ink_brush(&gt1, Some((&gt2, &gt3)), w, h, recipe_name, cfg)
            } else {
                calibrate_ink_brush(&gt1, None, w, h, recipe_name, cfg)
            }
        };
        let reflex = match target_canvas_px {
            Some(px) => out.reflex_recipe.scale_for_canvas(px),
            None => out.reflex_recipe.clone(),
        };
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        return Ok(json!({
            "ok": true,
            "medium": "chinese_ink",
            "mode": if region_sample.is_some() { "canvas_region" } else if multi_stroke { "multi_stroke_joint" } else { "single_stroke" },
            "score": (out.score * 10.0).round() / 10.0,
            "trials_used": out.trials_used,
            "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
            "recipe": out.params,
            "reflex_recipe": reflex,
            "reflex_payload_bytes": reflex.payload_bytes(),
        }));
    }

    // Continuous ABI v2 mediums via yanshi-medium-host (oil / watercolor / pencil / marker)
    let _bounds: [ParamBound; 4] = medium_param_bounds(medium)?;
    let strokes = default_calibration_strokes(w, h);
    let (bg_rgba, tip_color) = if let Some((_, _, bg, tip)) = region_sample {
        (bg, parse_optional_rgba(args).unwrap_or(tip))
    } else {
        (
            [245u8, 240, 228, 255],
            parse_optional_rgba(args).unwrap_or([0.18, 0.28, 0.42, 0.90]),
        )
    };

    if layers > 1 {
        let layer_colors = vec![tip_color; layers];
        let layer_strokes: Vec<_> = strokes.iter().take(layers).cloned().collect();
        let gt_comp = if let Some((ref rgba, _, _, _)) = region_sample {
            rgba.clone()
        } else {
            let mut buf = vec![0u8; w * h * 4];
            for px in buf.chunks_exact_mut(4) {
                px.copy_from_slice(&bg_rgba);
            }
            let preset = medium_preset_settings(medium, target_style, tip_color);
            render_medium_patch(medium, w, h, bg_rgba, &layer_strokes[0], &preset)?
        };
        let per_layer = (trials / layers).clamp(24, 80);
        let (layer_settings, score, used) = invert_medium_layers(
            medium,
            w,
            h,
            bg_rgba,
            &layer_colors,
            &layer_strokes,
            &gt_comp,
            2,
            per_layer,
            seed,
        )?;
        let layers_json: Vec<Value> = layer_settings
            .iter()
            .map(|s| {
                json!({
                    "size": (s.size * 10.0).round() / 10.0,
                    "load": (s.load * 1000.0).round() / 1000.0,
                    "wetness": (s.wetness * 1000.0).round() / 1000.0,
                    "texture": (s.texture * 1000.0).round() / 1000.0,
                })
            })
            .collect();
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        return Ok(json!({
            "ok": true,
            "medium": medium,
            "mode": format!("{layers}layer_alternating"),
            "score": (score * 10.0).round() / 10.0,
            "trials_used": used,
            "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
            "layers_recipes": layers_json,
        }));
    }

    let cfg = CalibrationConfig {
        trials,
        lhs_samples: 0,
        generations: 4,
        seed,
    };
    let out = if let Some((ref rgba, _, _, _)) = region_sample {
        calibrate_medium_brush(
            medium,
            w,
            h,
            bg_rgba,
            tip_color,
            &[(&strokes[0], rgba.as_slice())],
            recipe_name,
            cfg,
        )?
    } else {
        let preset = medium_preset_settings(medium, target_style, tip_color);
        let gt0 = render_medium_patch(medium, w, h, bg_rgba, &strokes[0], &preset)?;
        if multi_stroke {
            let gt1 = render_medium_patch(medium, w, h, bg_rgba, &strokes[1], &preset)?;
            calibrate_medium_brush(
                medium,
                w,
                h,
                bg_rgba,
                tip_color,
                &[(&strokes[0], &gt0), (&strokes[1], &gt1)],
                recipe_name,
                cfg,
            )?
        } else {
            calibrate_medium_brush(
                medium,
                w,
                h,
                bg_rgba,
                tip_color,
                &[(&strokes[0], &gt0)],
                recipe_name,
                cfg,
            )?
        }
    };
    let reflex = match target_canvas_px {
        Some(px) => out.reflex_recipe.scale_for_canvas(px),
        None => out.reflex_recipe.clone(),
    };
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(json!({
        "ok": true,
        "medium": medium,
        "mode": if region_sample.is_some() { "canvas_region" } else if multi_stroke { "multi_stroke_joint" } else { "single_stroke" },
        "score": (out.score * 10.0).round() / 10.0,
        "trials_used": out.trials_used,
        "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
        "ready_stroke_args": {
            "medium": medium,
            "size": (out.settings.size * 10.0).round() / 10.0,
            "load": (out.settings.load * 1000.0).round() / 1000.0,
            "wetness": (out.settings.wetness * 1000.0).round() / 1000.0,
            "texture": (out.settings.texture * 1000.0).round() / 1000.0,
            "color": out.settings.color,
        },
        "reflex_recipe": reflex,
        "reflex_payload_bytes": reflex.payload_bytes(),
    }))
}

/// `invert_reference_brushes`：按画布上圈出的多个局部区域批量反推“本作专属笔墨配方表（Brush Palette JSON）”。
pub(super) fn read_invert_reference_brushes(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let t0 = Instant::now();
    let medium_owned = require_str(args, "medium")?;
    let medium = medium_owned.as_str();
    let regions = require_array(args, "regions")?;
    if regions.is_empty() || regions.len() > 12 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "regions 必须提供 1 到 12 个待反推区域".to_string()
        ));
    }
    let trials_per_region = args
        .get("trials_per_region")
        .and_then(Value::as_u64)
        .unwrap_or(80)
        .clamp(24, 240);
    let layers = args.get("layers").and_then(Value::as_u64).unwrap_or(1).clamp(1, 3);
    let base_seed = args
        .get("seed")
        .and_then(Value::as_u64)
        .unwrap_or(2026_1230);

    let mut palette = Vec::with_capacity(regions.len());
    for (idx, item) in regions.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("regions[{idx}] 必须是对象，包含 name / x / y / w / h")
            )
        })?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("region");
        let sub_args = json!({
            "medium": medium,
            "region": {
                "x": obj.get("x").cloned().unwrap_or(json!(0)),
                "y": obj.get("y").cloned().unwrap_or(json!(0)),
                "w": obj.get("w").cloned().unwrap_or(json!(128)),
                "h": obj.get("h").cloned().unwrap_or(json!(128)),
            },
            "recipe_name": name,
            "layers": layers,
            "trials": trials_per_region,
            "seed": base_seed.wrapping_add(idx as u64 * 31),
        });
        let res = read_calibrate_brush(ctx, &sub_args)?;
        palette.push(json!({
            "name": name,
            "region": sub_args["region"],
            "result": res,
        }));
    }

    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(json!({
        "ok": true,
        "medium": medium,
        "regions_count": palette.len(),
        "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
        "palette": palette,
    }))
}


/// `optimize_calligraphy_layout`：在当前画布（或指定 region）上启发式搜索零压景、带印章安全区与左右重心平衡的竖排题诗落位。
pub(super) fn read_optimize_calligraphy_layout(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let t0 = Instant::now();
    let num_cols = args
        .get("num_cols")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 8) as usize;
    let chars_per_col = args
        .get("chars_per_col")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 20) as usize;
    let trials = args
        .get("trials")
        .and_then(Value::as_u64)
        .unwrap_or(160)
        .clamp(40, 400) as usize;
    let seed = args
        .get("seed")
        .and_then(Value::as_u64)
        .unwrap_or(2026_1230);

    let bbox: Bbox = if let Some(reg_val) = args.get("region").filter(|v| !v.is_null()) {
        parse_bbox(reg_val)?
    } else {
        let state = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| crate::tools::err_detail!(ReferenceNotFound, format!("文档 {} 不存在", ctx.doc_id)))?.state();
        Bbox::new(0.0, 0.0, f64::from(state.width), f64::from(state.height))
    };
    let (rw, rh, pixels) = ctx.workspace.render_region_raw(&ctx.doc_id, bbox)?;
    if pixels.is_empty() || rw == 0 || rh == 0 {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            "画布区域没有像素可供题诗排版分析".to_string()
        ));
    }

    // Downsample to <= 180px max edge for millisecond Chamfer EDT + LHS/Elite search
    let max_side = 180usize;
    let (sw, sh) = (rw as usize, rh as usize);
    let scale = (max_side as f32 / sw.max(sh) as f32).min(1.0);
    let dw = ((sw as f32 * scale).round() as usize).clamp(32, max_side);
    let dh = ((sh as f32 * scale).round() as usize).clamp(32, max_side);

    let (_, ink_field, _, _) = downsample_rgba_and_ink(&pixels, sw, sh, dw, dh);
    let ink_mask: Vec<bool> = ink_field.iter().map(|&v| v > 0.08).collect();
    let res = optimize_calligraphy_layout(&ink_mask, dw, dh, num_cols, chars_per_col, trials, seed);

    let sx = bbox.w as f32 / dw as f32;
    let sy = bbox.h as f32 / dh as f32;
    let x0 = bbox.x as f32 + res.bbox[0] * sx;
    let y0 = bbox.y as f32 + res.bbox[1] * sy;
    let x1 = bbox.x as f32 + res.bbox[2] * sx;
    let y1 = bbox.y as f32 + res.bbox[3] * sy;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    Ok(json!({
        "ok": true,
        "overlap_ratio": (res.overlap_ratio * 10000.0).round() / 10000.0,
        "min_clearance_px": (res.min_clearance_px * sx.min(sy) * 10.0).round() / 10.0,
        "score": (res.score * 10.0).round() / 10.0,
        "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
        "font_px": (res.font_px * sx.min(sy) * 10.0).round() / 10.0,
        "col_gap_mult": (res.col_gap_mult * 100.0).round() / 100.0,
        "ready_calligraphy_box": {
            "x": x0.round(),
            "y": y0.round(),
            "w": (x1 - x0).max(1.0).round(),
            "h": (y1 - y0).max(1.0).round(),
        },
    }))
}

fn parse_target_rgb3(args: &Value) -> Result<[f32; 3]> {
    if let Some(hex) = args.get("target_color").and_then(Value::as_str) {
        let h = hex.trim().trim_start_matches('#');
        if h.len() == 6 {
            let r = u8::from_str_radix(&h[0..2], 16).ok();
            let g = u8::from_str_radix(&h[2..4], 16).ok();
            let b = u8::from_str_radix(&h[4..6], 16).ok();
            if let (Some(r), Some(g), Some(b)) = (r, g, b) {
                return Ok([f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0]);
            }
        }
    }
    if let Some(arr) = args.get("target_color").and_then(Value::as_array) {
        if arr.len() >= 3 {
            let mut r = arr[0].as_f64().unwrap_or(0.3) as f32;
            let mut g = arr[1].as_f64().unwrap_or(0.45) as f32;
            let mut b = arr[2].as_f64().unwrap_or(0.45) as f32;
            if r > 1.0 || g > 1.0 || b > 1.0 {
                r /= 255.0;
                g /= 255.0;
                b /= 255.0;
            }
            return Ok([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
        }
    }
    Err(crate::tools::err_detail!(
        InvalidArgument,
        "target_color 必须是 [r, g, b]（0..1 或 0..255）或 #RRGGBB 十六进制色值".to_string()
    ))
}

/// `invert_km8_pigment`：给定目标 sRGB 颜色，在 8 波段 Kubelka-Munk 光谱空间反推国画矿物颜料配比（花青/石绿/石青/赭石/朱砂）。
pub(super) fn read_invert_km8_pigment(
    _ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let t0 = Instant::now();
    let target_rgb = parse_target_rgb3(args)?;
    let trials = args
        .get("trials")
        .and_then(Value::as_u64)
        .unwrap_or(200)
        .clamp(60, 500) as usize;
    let seed = args
        .get("seed")
        .and_then(Value::as_u64)
        .unwrap_or(2026_1230);

    let rec = invert_km8_pigment_recipe(target_rgb, trials, seed);
    let mut pigments: Vec<Value> = KM8_PIGMENT_NAMES
        .iter()
        .enumerate()
        .map(|(i, &name)| {
            json!({
                "name": name,
                "weight": (rec.weights[i] * 1000.0).round() / 1000.0,
            })
        })
        .collect();
    pigments.sort_by(|a, b| {
        b["weight"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["weight"].as_f64().unwrap_or(0.0))
    });
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(json!({
        "ok": true,
        "delta_e": (rec.delta_e * 100.0).round() / 100.0,
        "score": (rec.score * 10.0).round() / 10.0,
        "dilution": (rec.dilution * 1000.0).round() / 1000.0,
        "reconstructed_rgb": [
            (rec.reconstructed_rgb[0] * 1000.0).round() / 1000.0,
            (rec.reconstructed_rgb[1] * 1000.0).round() / 1000.0,
            (rec.reconstructed_rgb[2] * 1000.0).round() / 1000.0,
        ],
        "pigments": pigments,
        "elapsed_ms": (elapsed_ms * 10.0).round() / 10.0,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::document::{DocumentSettings, NewDocument};
    use crate::service::Workspace;
    use crate::tools::{ToolContext, ToolRegistry};

    fn test_workspace(tag: &str) -> Workspace {
        let root = std::env::temp_dir().join(format!("yanshi-calib-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc_cal", 128, 128), "test:cal", "s")
            .unwrap();
        ws
    }

    #[test]
    fn calibrate_brush_end_to_end_across_all_continuous_mediums() {
        let mut ws = test_workspace("all-mediums");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc_cal", "test:cal", "s");

        // 1. Chinese ink multi-stroke joint calibration
        let ink = registry.call(
            &mut ctx,
            "calibrate_brush",
            &json!({
                "medium": "chinese_ink",
                "target_style": "feibai_dry",
                "multi_stroke": true,
                "trials": 150,
                "target_canvas_px": 2048
            }),
        );
        assert_eq!(ink["ok"], json!(true), "ink calibration failed: {ink}");
        assert!(ink["score"].as_f64().unwrap_or(0.0) > 75.0, "score too low: {ink}");
        assert_eq!(ink["reflex_recipe"]["reference_canvas_px"], json!(2048));

        // 2. Chinese ink 3-layer alternating inversion
        let ink3 = registry.call(
            &mut ctx,
            "calibrate_brush",
            &json!({
                "medium": "chinese_ink",
                "layers": 3,
                "trials": 100
            }),
        );
        assert_eq!(ink3["ok"], json!(true), "ink 3-layer failed: {ink3}");
        assert_eq!(ink3["layers_recipes"].as_array().map(Vec::len), Some(3));

        // 3. Watercolor / Oil / Pencil / Marker live plugin calibration
        for medium in ["watercolor", "oil", "pencil", "marker"] {
            let res = registry.call(
                &mut ctx,
                "calibrate_brush",
                &json!({
                    "medium": medium,
                    "target_style": "wet_wash",
                    "trials": 45
                }),
            );
            assert_eq!(res["ok"], json!(true), "{medium} calibration failed: {res}");
            assert!(res["ready_stroke_args"]["size"].as_f64().unwrap_or(0.0) >= 2.0);
        }

        // 4. Pixel explicitly declined with helpful guidance
        let px = registry.call(&mut ctx, "calibrate_brush", &json!({ "medium": "pixel" }));
        assert_eq!(px["ok"], json!(false));
    }

    #[test]
    fn invert_reference_brushes_returns_multi_region_palette() {
        let mut ws = test_workspace("palette");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc_cal", "test:cal", "s");

        let res = registry.call(
            &mut ctx,
            "invert_reference_brushes",
            &json!({
                "medium": "chinese_ink",
                "trials_per_region": 40,
                "regions": [
                    { "name": "pine_dry", "x": 0, "y": 0, "w": 64, "h": 64 },
                    { "name": "distant_mist", "x": 64, "y": 0, "w": 64, "h": 64 }
                ]
            }),
        );
        assert_eq!(res["ok"], json!(true), "invert_reference_brushes failed: {res}");
        assert_eq!(res["regions_count"], json!(2));
        assert_eq!(res["palette"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn calligraphy_layout_and_km8_pigment_tools_end_to_end() {
        let mut ws = test_workspace("callig-km8");
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc_cal", "test:cal", "s");

        let lay = registry.call(
            &mut ctx,
            "optimize_calligraphy_layout",
            &json!({ "num_cols": 2, "chars_per_col": 5, "trials": 120 }),
        );
        assert_eq!(lay["ok"], json!(true), "calligraphy layout failed: {lay}");
        assert_eq!(lay["overlap_ratio"], json!(0.0));

        let km = registry.call(
            &mut ctx,
            "invert_km8_pigment",
            &json!({ "target_color": "#4E7A78", "trials": 200 }),
        );
        assert_eq!(km["ok"], json!(true), "km8 pigment failed: {km}");
        assert!(km["delta_e"].as_f64().unwrap_or(99.0) < 3.0);
    }
}
