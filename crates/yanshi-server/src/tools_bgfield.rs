//! **`fit_background_field`**：把**掩膜外**的像素拟合成**平滑背景场**，铺进**掩膜内**（第 1447 轮）。

use serde_json::{json, Value};

use yanshi_core::Bbox;
use yanshi_render::png::encode_png;

use super::*;

#[inline]
fn term_count(degree: u32) -> usize {
    ((degree + 1) * (degree + 2) / 2) as usize
}

#[inline]
fn fill_basis(degree: u32, u: f64, v: f64, v2: f64, v3: f64) -> [f64; 10] {
    let mut row = [0.0f64; 10];
    row[0] = 1.0;
    if degree >= 1 {
        row[1] = u;
        row[2] = v;
    }
    if degree >= 2 {
        let u2 = u * u;
        row[3] = u2;
        row[4] = u * v;
        row[5] = v2;
        if degree >= 3 {
            row[6] = u2 * u;
            row[7] = u2 * v;
            row[8] = u * v2;
            row[9] = v3;
        }
    }
    row
}

fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for col in 0..n {
        let mut piv = col;
        for row in col + 1..n {
            if a[row][col].abs() > a[piv][col].abs() {
                piv = row;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let d = a[col][col];
        for slot in a[col].iter_mut().skip(col) {
            *slot /= d;
        }
        b[col] /= d;
        for row in 0..n {
            if row == col {
                continue;
            }
            let f = a[row][col];
            if f == 0.0 {
                continue;
            }
            let pivot: Vec<f64> = a[col].iter().skip(col).copied().collect();
            for (k, slot) in a[row].iter_mut().enumerate().skip(col) {
                *slot -= f * pivot[k - col];
            }
            b[row] -= f * b[col];
        }
    }
    Some(b)
}

pub(super) fn write_fit_background_field(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let mask = args.get("mask").ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "缺少 mask（掩膜形状，写法同 fill_region 的 shape）"
        )
    })?;
    let parsed = parse_smart_shape(mask, "fit_background_field")?;
    let degree = args
        .get("degree")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(0, 3) as u32;
    let stride = args
        .get("sample_stride")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 16) as usize;
    let margin_frac = args
        .get("margin")
        .and_then(Value::as_f64)
        .unwrap_or(0.25)
        .clamp(0.0, 2.0);

    let (bx0, by0, bx1, by1) = parsed.bbox;
    let (mw, mh) = ((bx1 - bx0).max(1.0), (by1 - by0).max(1.0));
    let mx = (mw * margin_frac).max(16.0);
    let my = (mh * margin_frac).max(16.0);
    let (doc_w, doc_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| (d.state().width as f64, d.state().height as f64))
        .unwrap_or((4096.0, 4096.0));
    let sx0 = (bx0 - mx).clamp(0.0, doc_w - 1.0);
    let sy0 = (by0 - my).clamp(0.0, doc_h - 1.0);
    let sx1 = (bx1 + mx).clamp(sx0 + 1.0, doc_w);
    let sy1 = (by1 + my).clamp(sy0 + 1.0, doc_h);

    let region = Bbox::new(sx0, sy0, sx1, sy1);
    let (rw, rh, pixels) = ctx
        .workspace
        .render_region_raw_layer(&ctx.doc_id, region, &layer_id)?;
    if rw == 0 || rh == 0 || pixels.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "图层在掩膜周围没有像素 ⇒ 无从拟合".to_owned()
        ));
    }

    let n = term_count(degree);
    let mut ata = vec![vec![0.0f64; n]; n];
    let mut atb = [vec![0.0f64; n], vec![0.0f64; n], vec![0.0f64; n]];
    let mut sum = [0.0f64; 3];
    let mut sumsq = [0.0f64; 3];
    let mut samples = 0usize;
    let rw_u = rw as usize;
    let rh_u = (rh as usize).min(pixels.len() / (rw_u * 4));
    let span_x = (sx1 - sx0).max(1e-9);
    let span_y = (sy1 - sy0).max(1e-9);
    let est_samples = rw_u.div_ceil(stride) * rh_u.div_ceil(stride);
    let mut cache: Vec<[f64; 10]> = Vec::with_capacity(est_samples);
    let mut ys: Vec<[f64; 3]> = Vec::with_capacity(est_samples);
    for gy in (0..rh_u).step_by(stride) {
        let dy = sy0 + gy as f64 + 0.5;
        let v = (dy - sy0) / span_y;
        let v2 = v * v;
        let v3 = v2 * v;
        let row_off = gy * rw_u * 4;
        for gx in (0..rw_u).step_by(stride) {
            let off = row_off + gx * 4;
            let px = &pixels[off..off + 4];
            if px[3] < 8 {
                continue;
            }
            let dx = sx0 + gx as f64 + 0.5;
            if parsed.contains(dx, dy) {
                continue;
            }
            let u = (dx - sx0) / span_x;
            let row = fill_basis(degree, u, v, v2, v3);
            let p0 = f64::from(px[0]);
            let p1 = f64::from(px[1]);
            let p2 = f64::from(px[2]);
            for i in 0..n {
                let ri = row[i];
                let ata_i = &mut ata[i];
                for j in i..n {
                    ata_i[j] += ri * row[j];
                }
                atb[0][i] += ri * p0;
                atb[1][i] += ri * p1;
                atb[2][i] += ri * p2;
            }
            sum[0] += p0;
            sum[1] += p1;
            sum[2] += p2;
            sumsq[0] += p0 * p0;
            sumsq[1] += p1 * p1;
            sumsq[2] += p2 * p2;
            cache.push(row);
            ys.push([p0, p1, p2]);
            samples += 1;
        }
    }
    #[allow(clippy::needless_range_loop)]
    for i in 0..n {
        for j in (i + 1)..n {
            ata[j][i] = ata[i][j];
        }
    }
    if samples < n * 2 {
        crate::tools::bail_invalid!("掩膜外可用的采样点只有 {samples} 个（degree {degree} 至少要 {} 个）⇒ 请减小 degree 或扩大掩膜周围区域", n * 2 );
    }

    let mut coeffs = [[0.0f64; 10]; 3];
    for c in 0..3 {
        let sol = solve(ata.clone(), atb[c].clone()).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                "拟合矩阵奇异（采样点退化？）⇒ 请换 degree 或加大 margin"
            )
        })?;
        for (i, v) in sol.iter().enumerate() {
            coeffs[c][i] = *v;
        }
    }
    let mut sq = [0.0f64; 3];
    for (row, y) in cache.iter().zip(ys.iter()) {
        for c in 0..3 {
            let mut pred = 0.0;
            for (i, r) in row.iter().enumerate().take(n) {
                pred += coeffs[c][i] * r;
            }
            let d = pred - y[c];
            sq[c] += d * d;
        }
    }
    let rms = [
        (sq[0] / samples as f64).sqrt(),
        (sq[1] / samples as f64).sqrt(),
        (sq[2] / samples as f64).sqrt(),
    ];

    let sample_std = {
        let n_f = samples as f64;
        let mut sd = [0.0f64; 3];
        for c in 0..3 {
            let mean = sum[c] / n_f;
            sd[c] = (sumsq[c] / n_f - mean * mean).max(0.0).sqrt();
        }
        sd
    };

    let (ow, oh) = (mw.ceil() as u32, mh.ceil() as u32);
    if ow == 0 || oh == 0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "掩膜 bbox 为空".to_owned()
        ));
    }
    let mut out = vec![0u8; (ow as usize) * (oh as usize) * 4];
    let mut filled = 0usize;
    let mut lo = u8::MAX;
    let mut hi = u8::MIN;
    let mut clamped = 0usize;
    for oy in 0..oh {
        let dy = by0 + f64::from(oy) + 0.5;
        let v = (dy - sy0) / span_y;
        let v2 = v * v;
        let v3 = v2 * v;
        let row_off = (oy as usize) * (ow as usize) * 4;
        for ox in 0..ow {
            let dx = bx0 + f64::from(ox) + 0.5;
            if !parsed.contains(dx, dy) {
                continue;
            }
            let u = (dx - sx0) / span_x;
            let row = fill_basis(degree, u, v, v2, v3);
            let i = row_off + (ox as usize) * 4;
            for c in 0..3 {
                let mut pred = 0.0;
                for (k, r) in row.iter().enumerate().take(n) {
                    pred += coeffs[c][k] * r;
                }
                #[allow(clippy::manual_range_contains)]
                if pred < -0.5 || pred > 255.5 {
                    clamped += 1;
                }
                let v = pred.round().clamp(0.0, 255.0) as u8;
                out[i + c] = v;
                if v < lo {
                    lo = v;
                }
                if v > hi {
                    hi = v;
                }
            }
            out[i + 3] = 255;
            filled += 1;
        }
    }
    if filled == 0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "掩膜内没有一个像素（形状太小或不在画布内）".to_owned()
        ));
    }

    let png = encode_png(ow, oh, &out)
        .ok_or_else(|| crate::tools::err_detail!(InvalidArgument, "PNG 编码失败".to_owned()))?;
    let blob_hash = ctx.workspace.store().put(&png)?;
    let placed = super::tools_bitmap::write_import_image(
        ctx,
        &json!({
            "layer_id": layer_id,
            "object_id": args
                .get("object_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!(
                    "bgfield_{}_{}",
                    ctx.doc_id,
                    ctx.workspace
                        .document(&ctx.doc_id)
                        .map(|d| d.state().head_seq)
                        .unwrap_or(0)
                )),
            "bitmap": {
                "blob_hash": blob_hash.to_string(),
                "size": png.len(),
                "mime_type": "image/png",
            },
            "region": { "x": bx0, "y": by0, "width": ow, "height": oh },
        }),
    )?;
    if placed.get("ok").and_then(Value::as_bool) != Some(true) {
        let why = placed
            .get("context")
            .and_then(|c| c.get("detail"))
            .and_then(Value::as_str)
            .unwrap_or("（import_image 没给原因）");
        crate::tools::bail_invalid!(
            "拟合完成但**落位失败** ⇒ {why}（图层 {layer_id} 可能不接受位图对象）"
        );
    }

    let mut warnings: Vec<String> = Vec::new();
    if (hi.saturating_sub(lo)) < 2 {
        warnings.push(format!(
            "拟合出来的场**几乎是单色**（{lo}..{hi}，跨度 < 2）⇒ 这**不是没画**，是**画成了单色** ✗；\
             常见原因：**掩膜外的像素本来就是单色**（空图层、或外面全被某个纯色盖住）\
             ⇒ 想让场有变化，请确保掩膜外是**真的有明暗变化**的背景"
        ));
    }
    if clamped > 0 {
        warnings.push(format!(
            "有 **{clamped}** 个通道值**超出 0-255** 被夹紧（多项式**过冲**）⇒ 这些像素的颜色**不是**拟合值 ✗\
             ⇒ 常见原因：**degree 太高**（换小一阶）或**掩膜外有离群亮/暗点**（加大 `margin` 让采样更远）"
        ));
    }
    let warnings_value = if warnings.is_empty() {
        Value::Null
    } else {
        json!(warnings)
    };

    Ok(json!({
        "ok": true,
        "degree": degree,
        "effective_sample_stride": stride,
        "effective_margin": margin_frac,
        "samples": samples,
        "residual_rms": [rms[0], rms[1], rms[2]],
        "sample_std": [sample_std[0], sample_std[1], sample_std[2]],
        "residual_ratio": [
            if sample_std[0] > 1e-9 { rms[0] / sample_std[0] } else { 0.0 },
            if sample_std[1] > 1e-9 { rms[1] / sample_std[1] } else { 0.0 },
            if sample_std[2] > 1e-9 { rms[2] / sample_std[2] } else { 0.0 },
        ],
        "mask_bbox": [bx0, by0, bx1, by1],
        "filled_pixels": filled,
        "field_range": [lo, hi],
        "field_uniform": (hi.saturating_sub(lo)) < 2,
        "clamped_pixels": clamped,
        "warnings": warnings_value,
        "placed": placed,
    }))
}
