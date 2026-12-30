//! 全连续媒介（油画 / 水彩 / 铅笔 / 马克笔）统一启发式笔刷校准与反推适配器。
//!
//! 直接驱动 `yanshi-medium-host::paint_stroke_over`（真实生产级 ABI v2 插件），
//! 复用 `yanshi_core::calibration` 通用求解器实现：
//! - 单笔试笔校准与多笔联合反推（`calibrate_medium_brush`）
//! - 2–3 层透明罩染 / 油画厚涂叠层联合反推（`invert_medium_layers`）
//! - 对离散像素画（`pixel`）显式返回不支持连续启发式搜参的清晰提示。

use yanshi_core::calibration::{
    alternating_layer_optimize, heuristic_optimize, loss_to_score, perceptual_rgba_loss,
    BrushReflexRecipe, CalibrationConfig, CalibrationTarget, ParamBound,
};
use yanshi_core::{ErrorCode, ErrorContext, Result, YanshiError};

use crate::{paint_stroke_over, StrokeSettings};

/// 4 维连续媒介物理参数边界（`[size, load, wetness, texture]`）。
pub fn medium_param_bounds(medium_id: &str) -> Result<[ParamBound; 4]> {
    match medium_id {
        "oil" => Ok([
            ParamBound::new("size", 4.0, 42.0),
            ParamBound::new("load", 0.20, 1.00),
            ParamBound::new("wetness", 0.05, 0.92),
            ParamBound::new("texture", 0.00, 1.00),
        ]),
        "watercolor" => Ok([
            ParamBound::new("size", 4.0, 48.0),
            ParamBound::new("load", 0.12, 1.00),
            ParamBound::new("wetness", 0.10, 0.98),
            ParamBound::new("texture", 0.00, 1.00),
        ]),
        "pencil" => Ok([
            ParamBound::new("size", 2.0, 22.0),
            ParamBound::new("load", 0.18, 1.00),
            ParamBound::new("wetness", 0.00, 0.35),
            ParamBound::new("texture", 0.10, 1.00),
        ]),
        "marker" => Ok([
            ParamBound::new("size", 4.0, 36.0),
            ParamBound::new("load", 0.25, 1.00),
            ParamBound::new("wetness", 0.05, 0.70),
            ParamBound::new("texture", 0.00, 0.45),
        ]),
        "pixel" => Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(
                "pixel 属于离散网格媒介，请使用确定性抖动/调色板量化，无需连续物理启发式校准",
            ),
        )),
        other => Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!(
                "不支持校准的媒介 `{other}`；可用连续媒介：oil / watercolor / pencil / marker"
            )),
        )),
    }
}

/// 连续媒介校准输出。
#[derive(Clone, Debug)]
pub struct MediumCalibrationOutput {
    /// 媒介标识（`"oil" | "watercolor" | "pencil" | "marker"`）。
    pub medium_id: String,
    /// 反推得到的生产级 `StrokeSettings`（可直接传给 `paint_stroke` / `medium_stroke`）。
    pub settings: StrokeSettings,
    /// 还原评分（`0..=100`）。
    pub score: f32,
    /// 实际消耗试笔次数。
    pub trials_used: usize,
    /// 可序列化极简条件反射配方。
    pub reflex_recipe: BrushReflexRecipe,
}

/// 为指定媒介构造 3 条覆盖轻重/快慢变化的测试笔触轨迹（用于多笔联合反推）。
#[must_use]
pub fn default_calibration_strokes(w: usize, h: usize) -> [Vec<(f64, f64, f64)>; 3] {
    let wf = w as f64;
    let hf = h as f64;
    let mut s1 = Vec::with_capacity(18);
    let mut s2 = Vec::with_capacity(18);
    let mut s3 = Vec::with_capacity(18);
    for i in 0..18 {
        let u = i as f64 / 17.0;
        let sin_u = (u * core::f64::consts::PI).sin();
        s1.push((
            wf * (0.18 + 0.64 * u),
            hf * (0.74 - 0.48 * u),
            (0.35 + 0.60 * sin_u).clamp(0.15, 1.0),
        ));
        s2.push((
            wf * (0.20 + 0.60 * u),
            hf * (0.32 + 0.34 * u + 0.12 * sin_u),
            (0.65 + 0.35 * sin_u).clamp(0.20, 1.0),
        ));
        s3.push((
            wf * (0.22 + 0.56 * u),
            hf * (0.24 + 0.50 * u),
            (0.25 + 0.35 * sin_u).clamp(0.15, 0.85),
        ));
    }
    [s1, s2, s3]
}

fn composite_region_over(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    bbox_x: f64,
    bbox_y: f64,
    reg_w: usize,
    reg_h: usize,
    src: &[u8],
) {
    let ox = bbox_x.floor() as isize;
    let oy = bbox_y.floor() as isize;
    for ry in 0..reg_h {
        let dy = oy + ry as isize;
        if dy < 0 || dy >= dst_h as isize {
            continue;
        }
        for rx in 0..reg_w {
            let dx = ox + rx as isize;
            if dx < 0 || dx >= dst_w as isize {
                continue;
            }
            let si = (ry * reg_w + rx) * 4;
            let sa = f32::from(src[si + 3]) / 255.0;
            if sa <= 0.0 {
                continue;
            }
            let di = (dy as usize * dst_w + dx as usize) * 4;
            let inv = 1.0 - sa;
            for c in 0..3 {
                let blended = f32::from(src[si + c]) * sa + f32::from(dst[di + c]) * inv;
                dst[di + c] = blended.round().clamp(0.0, 255.0) as u8;
            }
            let out_a = (sa + (f32::from(dst[di + 3]) / 255.0) * inv).clamp(0.0, 1.0);
            dst[di + 3] = (out_a * 255.0).round() as u8;
        }
    }
}

/// 在离屏 `w × h` 纸面缓冲上用真实介质插件渲染一条笔触（RGBA8）。
pub fn render_medium_patch(
    medium_id: &str,
    w: usize,
    h: usize,
    bg_rgba: [u8; 4],
    points: &[(f64, f64, f64)],
    settings: &StrokeSettings,
) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; w * h * 4];
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg_rgba);
    }
    let (bbox, reg) = paint_stroke_over(medium_id, points, settings.clone(), None)?;
    let rw = (bbox.w.round() as usize).max(1);
    let rh = (bbox.h.round() as usize).max(1);
    if reg.len() >= rw * rh * 4 {
        composite_region_over(&mut buf, w, h, bbox.x, bbox.y, rw, rh, &reg);
    }
    Ok(buf)
}

/// 直接在真实介质插件（油画/水彩/铅笔/马克笔）上运行单笔或多笔联合启发式校准。
pub fn calibrate_medium_brush(
    medium_id: &str,
    w: usize,
    h: usize,
    bg_rgba: [u8; 4],
    tip_color: [f32; 4],
    gt_patches: &[(&[(f64, f64, f64)], &[u8])],
    recipe_name: &str,
    cfg: CalibrationConfig,
) -> Result<MediumCalibrationOutput> {
    let bounds = medium_param_bounds(medium_id)?;
    if gt_patches.is_empty() {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("至少需要 1 组目标笔触样本用于校准"),
        ));
    }

    struct MediumTarget<'a> {
        medium_id: &'a str,
        bounds: [ParamBound; 4],
        w: usize,
        h: usize,
        bg_rgba: [u8; 4],
        tip_color: [f32; 4],
        gt_patches: &'a [(&'a [(f64, f64, f64)], &'a [u8])],
    }

    impl CalibrationTarget for MediumTarget<'_> {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            let settings = StrokeSettings {
                size: f64::from(params[0]),
                color: self.tip_color,
                load: f64::from(params[1]),
                wetness: f64::from(params[2]),
                texture: f64::from(params[3]),
                point_colors: None,
            };
            let mut sum = 0.0f32;
            for (pts, gt) in self.gt_patches {
                match render_medium_patch(
                    self.medium_id,
                    self.w,
                    self.h,
                    self.bg_rgba,
                    pts,
                    &settings,
                ) {
                    Ok(pred) => sum += perceptual_rgba_loss(&pred, gt, self.w, self.h, None),
                    Err(_) => sum += 10.0,
                }
            }
            sum / self.gt_patches.len() as f32
        }
    }

    let target = MediumTarget {
        medium_id,
        bounds,
        w,
        h,
        bg_rgba,
        tip_color,
        gt_patches,
    };
    let res = heuristic_optimize(&target, cfg);
    let settings = StrokeSettings {
        size: f64::from(res.params[0]),
        color: tip_color,
        load: f64::from(res.params[1]),
        wetness: f64::from(res.params[2]),
        texture: f64::from(res.params[3]),
        point_colors: None,
    };
    let reflex_recipe = BrushReflexRecipe {
        name: recipe_name.to_owned(),
        medium: medium_id.to_owned(),
        reference_canvas_px: w as u32,
        params: vec![
            ("size".into(), res.params[0]),
            ("load".into(), res.params[1]),
            ("wetness".into(), res.params[2]),
            ("texture".into(), res.params[3]),
        ],
        score: res.score,
    };
    Ok(MediumCalibrationOutput {
        medium_id: medium_id.to_owned(),
        settings,
        score: res.score,
        trials_used: res.trials_used,
        reflex_recipe,
    })
}

/// 多层连续媒介（如水彩 3 层罩染、油画 3 层底涂+厚涂+高光）交替启发式联合反推。
#[allow(clippy::too_many_arguments)]
pub fn invert_medium_layers(
    medium_id: &str,
    w: usize,
    h: usize,
    bg_rgba: [u8; 4],
    layer_colors: &[[f32; 4]],
    layer_strokes: &[Vec<(f64, f64, f64)>],
    gt_composite_rgba: &[u8],
    rounds: usize,
    trials_per_layer: usize,
    seed: u64,
) -> Result<(Vec<StrokeSettings>, f32, usize)> {
    let bounds = medium_param_bounds(medium_id)?;
    let n_layers = layer_colors.len().min(layer_strokes.len());
    if n_layers == 0 {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("layer_colors 与 layer_strokes 至少需提供 1 层"),
        ));
    }

    let mut init = Vec::with_capacity(n_layers * 4);
    for _ in 0..n_layers {
        init.extend_from_slice(&[14.0, 0.65, 0.40, 0.35]);
    }

    let render_stack = |all_params: &[f32]| -> Vec<u8> {
        let mut buf = vec![0u8; w * h * 4];
        for px in buf.chunks_exact_mut(4) {
            px.copy_from_slice(&bg_rgba);
        }
        for li in 0..n_layers {
            let b = li * 4;
            let s = StrokeSettings {
                size: f64::from(all_params[b]),
                color: layer_colors[li],
                load: f64::from(all_params[b + 1]),
                wetness: f64::from(all_params[b + 2]),
                texture: f64::from(all_params[b + 3]),
                point_colors: None,
            };
            if let Ok((bbox, reg)) = paint_stroke_over(medium_id, &layer_strokes[li], s, None) {
                let rw = (bbox.w.round() as usize).max(1);
                let rh = (bbox.h.round() as usize).max(1);
                if reg.len() >= rw * rh * 4 {
                    composite_region_over(&mut buf, w, h, bbox.x, bbox.y, rw, rh, &reg);
                }
            }
        }
        buf
    };

    let res = alternating_layer_optimize(
        &bounds,
        n_layers,
        &init,
        rounds,
        trials_per_layer,
        seed,
        |_li, all_p| {
            let pred = render_stack(all_p);
            perceptual_rgba_loss(&pred, gt_composite_rgba, w, h, None)
        },
    );

    let final_buf = render_stack(&res.params);
    let score = loss_to_score(perceptual_rgba_loss(
        &final_buf,
        gt_composite_rgba,
        w,
        h,
        None,
    ));
    let mut out = Vec::with_capacity(n_layers);
    for li in 0..n_layers {
        let b = li * 4;
        out.push(StrokeSettings {
            size: f64::from(res.params[b]),
            color: layer_colors[li],
            load: f64::from(res.params[b + 1]),
            wetness: f64::from(res.params[b + 2]),
            texture: f64::from(res.params[b + 3]),
            point_colors: None,
        });
    }
    Ok((out, score, res.trials_used))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_medium_explicitly_declines_continuous_calibration() {
        assert!(medium_param_bounds("pixel").is_err());
    }

    #[test]
    fn all_four_continuous_medium_plugins_calibrate_accurately() {
        let (w, h) = (64, 64);
        let bg = [245u8, 240, 228, 255];
        let strokes = default_calibration_strokes(w, h);

        for (medium, color, gt_s) in [
            (
                "watercolor",
                [0.16f32, 0.36, 0.58, 0.85],
                StrokeSettings {
                    size: 16.0,
                    color: [0.16, 0.36, 0.58, 0.85],
                    load: 0.55,
                    wetness: 0.82,
                    texture: 0.45,
                    point_colors: None,
                },
            ),
            (
                "oil",
                [0.72f32, 0.28, 0.16, 1.0],
                StrokeSettings {
                    size: 14.0,
                    color: [0.72, 0.28, 0.16, 1.0],
                    load: 0.88,
                    wetness: 0.28,
                    texture: 0.72,
                    point_colors: None,
                },
            ),
            (
                "pencil",
                [0.18f32, 0.18, 0.20, 0.90],
                StrokeSettings {
                    size: 7.0,
                    color: [0.18, 0.18, 0.20, 0.90],
                    load: 0.72,
                    wetness: 0.08,
                    texture: 0.78,
                    point_colors: None,
                },
            ),
            (
                "marker",
                [0.85f32, 0.22, 0.35, 0.85],
                StrokeSettings {
                    size: 14.0,
                    color: [0.85, 0.22, 0.35, 0.85],
                    load: 0.78,
                    wetness: 0.32,
                    texture: 0.12,
                    point_colors: None,
                },
            ),
        ] {
            let gt0 = render_medium_patch(medium, w, h, bg, &strokes[0], &gt_s).unwrap();
            let gt1 = render_medium_patch(medium, w, h, bg, &strokes[1], &gt_s).unwrap();
            let out = calibrate_medium_brush(
                medium,
                w,
                h,
                bg,
                color,
                &[(&strokes[0], &gt0), (&strokes[1], &gt1)],
                &format!("{medium}_test"),
                CalibrationConfig {
                    trials: 60,
                    lhs_samples: 18,
                    generations: 4,
                    seed: 2026,
                },
            )
            .unwrap();
            assert!(
                out.score > 85.0,
                "{medium} 真实介质插件校准得分应 > 85，实得 {}",
                out.score
            );
        }
    }
}
