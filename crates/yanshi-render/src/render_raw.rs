//! 位图补丁解码、纹理拼接与 RAW 源显影（由 `render.rs` 拆分）。

use super::*;

use crate::png::decode_png;

/// **原始 RGBA 位图的 MIME** ✓（**旧工程与内核内部表示都用它** ✓）。
pub const RAW_RGBA_MIME: &str = "image/x-yanshi-raw";

/// **PNG 位图的 MIME** ✓（体积专题，第 1056 轮）：**存储用 PNG（无损 ✓、小 4~8× ✓）**，
pub const PNG_MIME: &str = "image/png";

/// **JPEG 位图的 MIME** ✓（照片导入）：存储用 JPEG（有损 ⇒ 只作**导入源** ✓），
pub const JPEG_MIME: &str = "image/jpeg";

/// **RAW 源对象的 MIME**（RAW 导入设计 v3 §4.1 定版）：blob **内容是相机 RAW 原文件**
pub const RAW_SOURCE_MIME: &str = "image/x-yanshi-rawsrc";

/// 该 MIME 是否为 RAW 源对象（设计 §9.3 的最小判定挂接点）。
pub fn is_raw_source_mime(mime_type: &str) -> bool {
    mime_type == RAW_SOURCE_MIME
}

/// **内核能解码的位图补丁 MIME**（单一事实来源 ✓）：[`fetch_raster_patch`] 的分派与
pub fn raster_mime_supported(mime_type: &str) -> bool {
    let supported = mime_type == RAW_RGBA_MIME || mime_type == PNG_MIME || mime_type == JPEG_MIME;
    #[cfg(feature = "raw")]
    let supported = supported || is_raw_source_mime(mime_type);
    supported
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::needless_range_loop)]
pub(super) fn quilt_patches(
    source: &[u8],
    sw: usize,
    sh: usize,
    target: (usize, usize),
    patch: usize,
    overlap: usize,
    candidates: usize,
    seed: u64,
    seam_min_error: bool,
    reference: Option<&[f32]>,
) -> Vec<u8> {
    let (tw, th) = target;
    let mut out = vec![0u8; tw * th * 4];
    let p = patch.min(sw).min(sh).max(1);
    let o = overlap.min(p / 2);
    let step = (p - o).max(1);
    let hash = |a: u64, b: u64, c: u64| -> u64 {
        let mut z = seed
            ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ c.wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 30;
        z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z ^= z >> 27;
        z = z.wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    // Precompute source pixel luminance once when reference guidance is enabled (100% bit-exact).
    let src_luma: Vec<f64> = if reference.is_some() {
        let mut luma = Vec::with_capacity(sw * sh);
        for px in source.chunks_exact(4).take(sw * sh) {
            luma.push(
                f64::from(px[0]) * 0.299 + f64::from(px[1]) * 0.587 + f64::from(px[2]) * 0.114,
            );
        }
        luma
    } else {
        Vec::new()
    };
    // Reusable flat scratch buffers for seam DP (zero per-cell heap allocations).
    let mut seam_cost: Vec<f64> = Vec::new();
    let mut seam_acc: Vec<f64> = Vec::new();
    let mut seam_path: Vec<usize> = Vec::new();
    let cand_count = candidates.max(1);

    let mut cell = 0u64;
    let mut y0 = 0usize;
    while y0 < th {
        let p_h = (th - y0).min(p);
        let top_h = if y0 > 0 { o.min(p_h) } else { 0 };
        let mut x0 = 0usize;
        while x0 < tw {
            let p_w = (tw - x0).min(p);
            let left_w = if x0 > 0 { o.min(p_w) } else { 0 };

            // Hoist reference patch mean out of the candidate loop (invariant across candidates).
            let ref_mean_and_n: Option<(f64, f64)> = reference.map(|field| {
                let mut ref_sum = 0.0f64;
                for yy in 0..p_h {
                    let row = &field[(y0 + yy) * tw + x0..(y0 + yy) * tw + x0 + p_w];
                    for &v in row {
                        ref_sum += f64::from(v);
                    }
                }
                let ref_n = (p_h * p_w) as f64;
                (if ref_n > 0.0 { ref_sum / ref_n } else { 0.0 }, ref_n)
            });

            let mut best: Option<(u64, usize, usize)> = None;
            for candidate in 0..cand_count {
                let bits = hash(cell, candidate as u64, 0);
                let sx = if sw > p {
                    (bits % (sw - p + 1) as u64) as usize
                } else {
                    0
                };
                let sy = if sh > p {
                    ((bits >> 32) % (sh - p + 1) as u64) as usize
                } else {
                    0
                };
                let mut cost = 0u64;
                // Top overlap band: rows 0..top_h, cols 0..p_w (all guaranteed filled).
                for yy in 0..top_h {
                    let s_off = ((sy + yy) * sw + sx) * 4;
                    let t_off = ((y0 + yy) * tw + x0) * 4;
                    cost += crate::simd::rgb_ssd_u8_row(
                        &out[t_off..t_off + p_w * 4],
                        &source[s_off..s_off + p_w * 4],
                    );
                }
                // Left overlap band: rows top_h..p_h, cols 0..left_w (all guaranteed filled).
                if left_w > 0 {
                    for yy in top_h..p_h {
                        let s_off = ((sy + yy) * sw + sx) * 4;
                        let t_off = ((y0 + yy) * tw + x0) * 4;
                        cost += crate::simd::rgb_ssd_u8_row(
                            &out[t_off..t_off + left_w * 4],
                            &source[s_off..s_off + left_w * 4],
                        );
                    }
                }
                if let Some((ref_mean, ref_n)) = ref_mean_and_n {
                    let mut cand_sum = 0.0f64;
                    for yy in 0..p_h {
                        let row = &src_luma[(sy + yy) * sw + sx..(sy + yy) * sw + sx + p_w];
                        for &l in row {
                            cand_sum += l;
                        }
                    }
                    let cand_n = ref_n;
                    if cand_n > 0.0 && ref_n > 0.0 {
                        let diff = cand_sum / cand_n - ref_mean;
                        cost += ((diff * diff) * 24.0 * cand_n.min(ref_n)) as u64;
                    }
                }
                if best.map(|(c, _, _)| cost < c).unwrap_or(true) {
                    best = Some((cost, sx, sy));
                }
            }
            let (_, sx, sy) = best.unwrap_or((0, 0, 0));
            let use_seam = seam_min_error && o > 1 && (top_h > 0 || left_w > 0);
            if use_seam {
                let rows = p_h;
                let cols = o.min(tw.saturating_sub(x0)).max(1);
                let total = rows * cols;
                seam_cost.resize(total, 0.0);
                seam_acc.resize(total, 0.0);
                seam_path.resize(rows, 0);
                for yy in 0..rows {
                    let ty = y0 + yy;
                    let row_base = yy * cols;
                    for xx in 0..cols {
                        let sx2 = ((sy + yy) * sw + (sx + xx)) * 4;
                        let tx2 = (ty * tw + (x0 + xx)) * 4;
                        let d0 = f64::from(out[tx2]) - f64::from(source[sx2]);
                        let d1 = f64::from(out[tx2 + 1]) - f64::from(source[sx2 + 1]);
                        let d2 = f64::from(out[tx2 + 2]) - f64::from(source[sx2 + 2]);
                        let c = d0 * d0 + d1 * d1 + d2 * d2;
                        seam_cost[row_base + xx] = c;
                        if yy == 0 {
                            seam_acc[xx] = c;
                        }
                    }
                }
                for yy in 1..rows {
                    let prev_base = (yy - 1) * cols;
                    let cur_base = yy * cols;
                    for xx in 0..cols {
                        let mut best_prev = seam_acc[prev_base + xx];
                        if xx > 0 {
                            best_prev = best_prev.min(seam_acc[prev_base + xx - 1]);
                        }
                        if xx + 1 < cols {
                            best_prev = best_prev.min(seam_acc[prev_base + xx + 1]);
                        }
                        seam_acc[cur_base + xx] = seam_cost[cur_base + xx] + best_prev;
                    }
                }
                if rows > 0 {
                    let last_base = (rows - 1) * cols;
                    let mut best_x = 0usize;
                    let mut best_v = f64::INFINITY;
                    for xx in 0..cols {
                        let v = seam_acc[last_base + xx];
                        if v < best_v {
                            best_v = v;
                            best_x = xx;
                        }
                    }
                    seam_path[rows - 1] = best_x;
                    for yy in (0..rows - 1).rev() {
                        let row_base = yy * cols;
                        let mut prev = seam_path[yy + 1];
                        let mut best_v = seam_acc[row_base + prev];
                        for xx in [prev.saturating_sub(1), prev + 1] {
                            if xx < cols && seam_acc[row_base + xx] < best_v {
                                best_v = seam_acc[row_base + xx];
                                prev = xx;
                            }
                        }
                        seam_path[yy] = prev;
                    }
                }
            }
            // Writeback: rows 0..top_h are filled for all 0..p_w;
            // rows top_h..p_h are filled for 0..left_w and unfilled for left_w..p_w.
            let inv_o = if o > 0 { 1.0f32 / o as f32 } else { 0.0 };
            for yy in 0..p_h {
                let ty = y0 + yy;
                let s_row = ((sy + yy) * sw + sx) * 4;
                let t_row = (ty * tw + x0) * 4;
                let filled_w = if yy < top_h { p_w } else { left_w };
                if filled_w > 0 && o > 0 {
                    let wy = if yy < o {
                        (yy + 1) as f32 / o as f32
                    } else {
                        1.0
                    };
                    let _ = inv_o;
                    let cut = if use_seam {
                        seam_path.get(yy).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    for xx in 0..filled_w {
                        let si = s_row + xx * 4;
                        let ti = t_row + xx * 4;
                        if seam_min_error && xx < o {
                            if xx < cut {
                                continue;
                            }
                            out[ti..ti + 4].copy_from_slice(&source[si..si + 4]);
                            continue;
                        }
                        let wx = if xx < o {
                            (xx + 1) as f32 / o as f32
                        } else {
                            1.0
                        };
                        let w = (wx * wy).clamp(0.0, 1.0);
                        for channel in 0..4 {
                            let old = f32::from(out[ti + channel]);
                            let new = f32::from(source[si + channel]);
                            out[ti + channel] =
                                (old + (new - old) * w).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
                if filled_w < p_w {
                    let byte_off = filled_w * 4;
                    let byte_len = (p_w - filled_w) * 4;
                    out[t_row + byte_off..t_row + byte_off + byte_len]
                        .copy_from_slice(&source[s_row + byte_off..s_row + byte_off + byte_len]);
                }
            }
            cell += 1;
            x0 += step;
        }
        y0 += step;
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fetch_raster_patch(
    store: &dyn BlobStore,
    blob: &yanshi_core::atom::BlobHash,
    mime_type: &str,
    declared_width: u32,
    declared_height: u32,
    object_id: &str,
    raw_develop: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
    missing_blobs: &mut Vec<String>,
) -> Result<Option<DecodedPixels>> {
    let bytes = match store.get(blob) {
        Ok(bytes) => bytes,
        Err(error) => {
            warnings.push(format!(
                "位图补丁缺少 blob ⇒ 这一块**没有画**（对象 {object_id}，blob {blob}）：{error} \
                 —— 工程包可能省略了它而本地又重放不出来；画面因此可能不完整 ✓"
            ));
            let missing = blob.to_string();
            if !missing_blobs.contains(&missing) {
                missing_blobs.push(missing);
            }
            return Ok(None);
        }
    };
    if mime_type == PNG_MIME {
        let (width, height, rgba8) = decode_png(&bytes).ok_or_else(|| {
            YanshiError::new(
                yanshi_core::ErrorCode::InvalidArgument,
                yanshi_core::ErrorContext::detail(format!(
                    "位图补丁 PNG 解码失败（对象 {object_id}）"
                )),
            )
            .with_object(object_id.to_owned())
            .with_blob(blob.to_string())
        })?;
        return Ok(Some(DecodedPixels::Rgba8(width, height, rgba8)));
    }
    if mime_type == JPEG_MIME {
        let (width, height, rgba8) = crate::jpeg::decode_jpeg(&bytes).ok_or_else(|| {
            YanshiError::new(
                yanshi_core::ErrorCode::InvalidArgument,
                yanshi_core::ErrorContext::detail(format!(
                    "位图补丁 JPEG 解码失败（对象 {object_id}；只支持 baseline/渐进式灰度与 \
                     RGB 彩色 JPEG，CMYK 请先转成 PNG）"
                )),
            )
            .with_object(object_id.to_owned())
            .with_blob(blob.to_string())
        })?;
        return Ok(Some(DecodedPixels::Rgba8(width, height, rgba8)));
    }
    if is_raw_source_mime(mime_type) {
        #[cfg(feature = "raw")]
        {
            let developed = develop_raw_source_recorded(&bytes, raw_develop, warnings)?;
            return Ok(Some(DecodedPixels::Linear(
                developed.width,
                developed.height,
                developed.rgb_linear,
            )));
        }
        #[cfg(not(feature = "raw"))]
        {
            let _ = raw_develop;
            return Err(YanshiError::new(
                yanshi_core::ErrorCode::InvalidArgument,
                yanshi_core::ErrorContext::detail(format!(
                    "该对象为 RAW 源（{RAW_SOURCE_MIME}），本构建未启用 raw feature，无法展开（对象 {object_id}）"
                )),
            )
            .with_object(object_id.to_owned())
            .with_blob(blob.to_string()));
        }
    }
    if mime_type != RAW_RGBA_MIME {
        warnings.push(format!(
            "位图补丁格式未实现: {mime_type}（对象 {object_id}，内核仅支持 {RAW_RGBA_MIME}、{PNG_MIME} 与 {JPEG_MIME}）"
        ));
        return Ok(None);
    }
    let expected = (declared_width as usize) * (declared_height as usize) * 4;
    if bytes.len() < expected {
        return Err(YanshiError::new(
            yanshi_core::ErrorCode::InvalidArgument,
            yanshi_core::ErrorContext::detail(format!(
                "位图补丁 {object_id} 字节数不足：期望 {expected}，实际 {}",
                bytes.len()
            )),
        )
        .with_object(object_id.to_owned())
        .with_blob(blob.to_string()));
    }
    Ok(Some(DecodedPixels::Rgba8(
        declared_width,
        declared_height,
        bytes[..expected].to_vec(),
    )))
}

/// RAW 展开挂接点（设计 v3 §9.3，第一包的最小集）：feature `raw` 开时才存在。
#[cfg(feature = "raw")]
pub fn develop_raw_source(
    bytes: &[u8],
    options: &yanshi_raw::DevelopOptions,
) -> Result<yanshi_raw::DevelopedImage> {
    let decoded = yanshi_raw::decode_bytes(bytes).map_err(raw_error_as_invalid_argument)?;
    let ctx = yanshi_raw::record_context(&decoded);
    let mut developed = yanshi_raw::develop(&decoded.frame, options, &ctx)
        .map_err(raw_error_as_invalid_argument)?;
    let mut notes = decoded.notes.clone();
    notes.extend(developed.notes.iter().cloned());
    developed.notes = notes;
    Ok(developed)
}

/// RAW 取图展开（设计 5.1，第二包）：凭对象 metadata 落账的 `raw_develop`
#[cfg(feature = "raw")]
pub fn develop_raw_source_recorded(
    bytes: &[u8],
    raw_develop: Option<&serde_json::Value>,
    warnings: &mut Vec<String>,
) -> Result<yanshi_raw::DevelopedImage> {
    develop_raw_source_tiered(bytes, raw_develop, None, warnings)
}

/// RAW 预览取图（C1-b，期 2）：在记录参数之上**强制预览档**
#[cfg(feature = "raw")]
pub fn develop_raw_source_preview(
    bytes: &[u8],
    raw_develop: Option<&serde_json::Value>,
    max_output_edge: u32,
    warnings: &mut Vec<String>,
) -> Result<yanshi_raw::DevelopedImage> {
    develop_raw_source_tiered(bytes, raw_develop, Some(max_output_edge), warnings)
}

#[cfg(feature = "raw")]
pub(super) fn develop_raw_source_tiered(
    bytes: &[u8],
    raw_develop: Option<&serde_json::Value>,
    record_tier_override: Option<u32>,
    warnings: &mut Vec<String>,
) -> Result<yanshi_raw::DevelopedImage> {
    let decoded = yanshi_raw::decode_bytes(bytes).map_err(raw_error_as_invalid_argument)?;
    let (options, mut developed) = match raw_develop {
        Some(value) => {
            let record: yanshi_raw::RawDevelopRecord = serde_json::from_value(value.clone())
                .map_err(|error| {
                    YanshiError::new(
                        yanshi_core::ErrorCode::InvalidArgument,
                        yanshi_core::ErrorContext::detail(format!(
                            "对象的 raw_develop 记录无法解析（{error}），拒绝按缺省参数展开"
                        )),
                    )
                })?;
            let mut options = yanshi_raw::DevelopOptions {
                wb: record.wb,
                demosaic: record.demosaic,
                pre_exposure_ev: record.pre_exposure_ev,
                highlight: record.highlight_recovery,
                tone: record.tone,
                tone_strength: record.tone_strength,
                max_output_edge: record.developed_max_edge,
            };
            if let Some(edge) = record_tier_override {
                options.max_output_edge = Some(edge);
            }
            let ctx = yanshi_raw::record_context(&decoded);
            warnings.extend(record.replay_gaps());
            let developed = match &record.applied_lens_profile {
                Some(profile) => {
                    let (plan, dropped) = yanshi_raw::lens::plan_from_applied_report(profile);
                    for item in dropped {
                        warnings.push(format!(
                            "对象的 raw_develop 记录里 {item} 无法从落账参数重建 ⇒ 本次重放**未施加**该项校正（其余项照常）"
                        ));
                    }
                    match plan {
                        Some(plan) => {
                            let lens_match =
                                record.lens_match.as_deref().unwrap_or("record_unspecified");
                            yanshi_raw::develop_with_lens(
                                &decoded.frame,
                                &options,
                                &ctx,
                                Some(yanshi_raw::LensExecution {
                                    plan: &plan,
                                    profile,
                                    lens_match,
                                }),
                            )
                            .map_err(raw_error_as_invalid_argument)?
                        }
                        None => {
                            warnings.push(
                                "对象的 raw_develop 记录带有 applied_lens_profile 但三项校正均无法重建，已按无校正展开".to_string(),
                            );
                            yanshi_raw::develop(&decoded.frame, &options, &ctx)
                                .map_err(raw_error_as_invalid_argument)?
                        }
                    }
                }
                None => yanshi_raw::develop(&decoded.frame, &options, &ctx)
                    .map_err(raw_error_as_invalid_argument)?,
            };
            (options, developed)
        }
        None => {
            let options = yanshi_raw::DevelopOptions {
                max_output_edge: record_tier_override,
                ..yanshi_raw::DevelopOptions::default()
            };
            let highlight = match options.highlight {
                yanshi_raw::HighlightMode::Chroma => "chroma",
                yanshi_raw::HighlightMode::Floor => "floor",
            };
            let tone = match options.tone {
                yanshi_raw::ToneMode::Standard => "standard",
                yanshi_raw::ToneMode::Off => "off",
            };
            warnings.push(format!(
                "RAW 源对象缺少 raw_develop 记录，已按缺省展开参数展开（设计 5.3）；\
                 高光档位 = {highlight}（导入契约缺省为 chroma ⇒ 与当年导入的像素可能不一致）；\
                 基调 = {tone}（导入契约缺省为 standard ⇒ 与当年导入的像素可能不一致）"
            ));
            let ctx = yanshi_raw::record_context(&decoded);
            let developed = yanshi_raw::develop(&decoded.frame, &options, &ctx)
                .map_err(raw_error_as_invalid_argument)?;
            (options, developed)
        }
    };
    let _ = options;
    let mut notes = decoded.notes.clone();
    notes.extend(developed.notes.iter().cloned());
    developed.notes = notes;
    Ok(developed)
}

/// RAW 入库识别探针挂接点（设计 5.3，第二包）：server／http 的入库通道经
#[cfg(feature = "raw")]
pub fn probe_raw_source(bytes: &[u8]) -> Option<yanshi_raw::RawProbe> {
    yanshi_raw::probe_raw(bytes)
}

#[cfg(feature = "raw")]
pub(super) fn raw_error_as_invalid_argument(error: yanshi_raw::RawError) -> YanshiError {
    YanshiError::new(
        yanshi_core::ErrorCode::InvalidArgument,
        yanshi_core::ErrorContext::detail(error.to_string()),
    )
}
