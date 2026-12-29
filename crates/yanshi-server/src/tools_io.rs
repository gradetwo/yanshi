//! **导出工具**（`export_project` / `export_book_pngs` / `export_png`）。

use super::*;

pub(super) fn write_export_project(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let path = match optional_str(args, "path") {
        Some(text) => Some(guarded_output_path(ctx, &text)?),
        None => None,
    };
    let mut delete_on_failure = DeleteTargetOnFailure::new(path.clone());
    let doc_id = match optional_str(args, "doc_id") {
        Some(explicit) => {
            crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &explicit)?;
            explicit
        }
        None => ctx.doc_id.clone(),
    };
    if ctx.workspace.document(&doc_id).is_none() {
        return Err(crate::tools::err_detail!(
            ReferenceNotFound,
            format!("文档 {doc_id} 未打开 ⇒ 无法导出")
        ));
    }
    let include_bitmaps = args
        .get("include_bitmaps")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let blob_bundle_mode =
        optional_str(args, "blob_bundle_mode").unwrap_or_else(|| "frontier".to_owned());
    let _probe_t0 = std::time::Instant::now();
    let _p3 = std::time::Instant::now();
    let _p3_mark = |tag: &str| {
        if std::env::var_os("YANSHI_TRACE_EXPORT3").is_some() {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("/tmp/yanshi-export3-trace.log")
                .and_then(|mut f| {
                    use std::io::Write;
                    writeln!(f, "EXPORT3 {tag} {} ms", _p3.elapsed().as_millis())
                });
        }
    };
    let head_seq = ctx
        .workspace
        .document(&doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    let cache_key: ExportResultKey = (
        env!("CARGO_PKG_VERSION").to_owned(),
        doc_id.clone(),
        head_seq,
        include_bitmaps,
        blob_bundle_mode.clone(),
    );
    let (tar, stats) = match export_result_lookup(&cache_key) {
        Some(hit) => hit,
        None => {
            let built =
                ctx.workspace
                    .export_project(&doc_id, include_bitmaps, &blob_bundle_mode)?;
            if built.1.kept_no_recipe == 0
                && built.1.kept_mismatch == 0
                && built.1.kept_missing == 0
            {
                export_result_remember(cache_key, built.clone());
            }
            built
        }
    };
    _p3_mark("export_project");
    if std::env::var_os("YANSHI_TRACE_EXPORT2").is_some() {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/tmp/yanshi-export2-trace.log")
            .and_then(|mut f| {
                use std::io::Write;
                writeln!(
                    f,
                    "EXPORT2 export_project={} ms tar_bytes={}",
                    _probe_t0.elapsed().as_millis(),
                    tar.len()
                )
            });
    }
    let _probe_t1 = std::time::Instant::now();

    {
        let (behind, width, height) = {
            let document = ctx.workspace.document(&doc_id).ok_or_else(|| {
                crate::tools::err_detail!(
                    ReferenceNotFound,
                    format!("文档 {doc_id} 未打开 ⇒ 无法落渲染缓存")
                )
            })?;
            (
                document.render_watermark() < document.head_seq(),
                document.state().width,
                document.state().height,
            )
        };
        if behind {
            let full = Bbox::new(0.0, 0.0, width as f64, height as f64);
            let _ = ctx.workspace.render_region(&doc_id, full)?;
        }
        if let Ok(document) = ctx.workspace.document_mut(&doc_id) {
            if !document.doc_thumbnail_is_current() {
                if std::env::var_os("YANSHI_TRACE_THUMBWARM").is_some() {
                    let c = document.cache_stats();
                    let _ = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open("/tmp/yanshi-thumbwarm-trace.log")
                        .and_then(|mut f| {
                            use std::io::Write;
                            writeln!(
                                f,
                                "THUMBWARM tiles={} used_bytes={} hits={} misses={} evictions={}",
                                c.tiles, c.used_bytes, c.hits, c.misses, c.evictions
                            )
                        });
                }
                if std::env::var_os("YANSHI_TRACE_THUMBSRC").is_some() {
                    if let Some(hash) = document.doc_thumbnail_hash_for_probe() {
                        let sz = document.store().size(&hash).unwrap_or(0);
                        let _ = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open("/tmp/yanshi-thumbsrc-trace.log")
                            .and_then(|mut f| {
                                use std::io::Write;
                                writeln!(f, "THUMBSRC doc_thumbnail_bytes={sz}")
                            });
                    } else {
                        let _ = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open("/tmp/yanshi-thumbsrc-trace.log")
                            .and_then(|mut f| {
                                use std::io::Write;
                                writeln!(f, "THUMBSRC none")
                            });
                    }
                }
                let _ = document.thumbnail(yanshi_render::thumb::ThumbKind::Doc256, None);
            }
            _p3_mark("thumbnail_doc256");
        }
        let _ = ctx.workspace.cache_document_preview(&doc_id);
        _p3_mark("cache_document_preview");
    }
    if let Some(path) = &path {
        std::fs::write(path, &tar).map_err(|error| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("写文件失败：{} ⇒ {error}", path.display())
            )
        })?;
    }
    let hash = ctx.workspace.store().put(&tar)?;
    _p3_mark("store_put");
    if std::env::var_os("YANSHI_TRACE_EXPORT2").is_some() {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/tmp/yanshi-export2-trace.log")
            .and_then(|mut f| {
                use std::io::Write;
                writeln!(
                    f,
                    "EXPORT2 store_put={} ms",
                    _probe_t1.elapsed().as_millis()
                )
            });
    }
    let mut value = json!({
        "url": format!("yanshi://blob/{hash}"),
        "blob_hash": hash.as_str(),
        "filename": format!("{doc_id}.yanshi"),
        "doc_id": doc_id,
        "bytes": tar.len(),
        "include_bitmaps": include_bitmaps,
        "blob_bundle_mode": blob_bundle_mode,
        "frontier_omitted_historical_blobs": stats.frontier_omitted_historical_blobs,
        "format": "tar (uncompressed)",
        "blob_count": stats.blob_count,
        "blob_bytes_plain": stats.blob_bytes_plain,
        "blob_bytes_packed": stats.blob_bytes_packed,
        "omitted": stats.omitted,
        "kept_no_recipe": stats.kept_no_recipe,
        "kept_no_recipe_reasons": stats.kept_no_recipe_reasons,
        "kept_mismatch": stats.kept_mismatch,
        "kept_missing": stats.kept_missing,
        "missing": stats.missing,
        "missing_body": stats.missing_body,
        "missing_derived": stats.missing_derived,
        "package_self_contained": stats.omitted == 0,
        "caliber_note": "missing_body 是存储侧口径（成功导出时恒为 0），不能用它判包自含性；判包请用 verify_package（complete 为真 ⇔ import 可重放）。omitted/missing_body/missing_derived 计去重后的 blob 哈希数，不是笔数；omitted > 0 的缺省包依赖导入重放，直接读包内 blobs/ 的消费方仍见缺失。",
        "missing_derived_note": "存储里缺失的派生索引数；按设计未装包的派生（tile 索引由本体位图重建，导出时不装包）另见 derived_not_packaged，不计入本栏",
        "derived_not_packaged": stats.derived_not_packaged,
    });
    if let Some(path) = &path {
        value["path"] = json!(path);
    }
    delete_on_failure.disarm();
    Ok(value)
}

pub(super) fn write_export_book_pngs(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let doc_ids: Vec<String> = match args.get("doc_ids").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    crate::tools::err_detail!(
                        InvalidArgument,
                        "doc_ids 里每一项都要是字符串（文档 id）"
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?,
        None => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "doc_ids 必须是数组（顺序就是页序）"
            ))
        }
    };
    if doc_ids.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "doc_ids 不能为空 ⇒ 一本书至少一页"
        ));
    }
    let dir = guarded_output_path(ctx, &require_str(args, "dir")?)?;
    std::fs::create_dir_all(&dir).map_err(|error| {
        crate::tools::err_detail!(
            PreconditionFailed,
            format!("建不了输出目录 {}：{error}", dir.display())
        )
    })?;
    let mut pages: Vec<Value> = Vec::new();
    for (index, doc_id) in doc_ids.iter().enumerate() {
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, doc_id)?;
        let (width, height, pixels) = {
            let document = ctx.workspace.document(doc_id).ok_or_else(|| {
                crate::tools::err_detail!(
                    ReferenceNotFound,
                    format!("第 {index} 页的文档 {doc_id} 未打开")
                )
            })?;
            let state = document.state();
            let region = yanshi_core::Bbox::new(0.0, 0.0, state.width as f64, state.height as f64);
            ctx.workspace.render_region_raw(doc_id, region)?
        };
        let png = yanshi_render::png::encode_png(width, height, &pixels).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("第 {index} 页尺寸不可用（{width}×{height}）")
            )
        })?;
        let path = dir.join(format!("p{index:02}.png"));
        std::fs::write(&path, &png).map_err(|error| {
            crate::tools::err_detail!(
                PreconditionFailed,
                format!("写不进 {}：{error}", path.display())
            )
        })?;
        pages.push(json!({
            "index": index,
            "doc_id": doc_id,
            "path": path.display().to_string(),
            "width": width,
            "height": height,
            "bytes": png.len(),
        }));
    }
    Ok(json!({
        "ok": true,
        "dir": dir.display().to_string(),
        "pages": pages,
        "count": doc_ids.len(),
        "note": "文件名的序号就是页序（p00 是第一页）⇒ 拼 PDF 时按这个顺序",
    }))
}

pub(super) fn write_export_png(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let export_explicit_max_px = explicit_max_px(args)?;
    let export_wants_image = wants_return_image(args);
    let path = guarded_output_path(ctx, &require_str(args, "path")?)?;
    let mut delete_on_failure = DeleteTargetOnFailure::new(Some(path.clone()));
    let region = match args.get("region") {
        Some(value) if !value.is_null() => parse_bbox(value)?,
        _ => {
            let document = crate::tools::open_doc(ctx)?;
            let state = document.state();
            yanshi_core::Bbox::new(0.0, 0.0, state.width as f64, state.height as f64)
        }
    };
    let lod = match optional_count(args, "lod")? {
        None => 0,
        Some(value) if value <= 3 => value as u32,
        Some(value) => {
            crate::tools::bail_invalid!(
                "lod 必须是 0..=3 的整数（收到 {value}）⇒ 0 = 全分辨率，1/2/3 逐档减半"
            );
        }
    };
    let render_started = std::time::Instant::now();
    let (width, height, pixels) = match optional_str(args, "layer_id") {
        Some(layer_id) => {
            ctx.workspace
                .render_region_raw_layer_with_lod(&ctx.doc_id, region, &layer_id, lod)?
        }
        None => ctx
            .workspace
            .render_region_raw_with_lod(&ctx.doc_id, region, lod)?,
    };
    ctx.time(Phase::Render, render_started);
    let render_warnings = ctx.workspace.last_render_warnings(&ctx.doc_id);
    let missing_blobs = ctx.workspace.last_missing_blobs(&ctx.doc_id);
    if !missing_blobs.is_empty() {
        let document = crate::tools::open_doc(ctx)?;
        let mut classes: std::collections::BTreeMap<
            String,
            std::collections::BTreeSet<crate::verify::RefClass>,
        > = std::collections::BTreeMap::new();
        for atom in document.log().atoms() {
            let refs: Vec<String> = atom
                .refs
                .blobs
                .iter()
                .map(|hash| hash.to_string())
                .collect();
            crate::verify::collect_atom_classes(&atom.payload, &refs, &mut classes);
        }
        let missing_body: Vec<String> = missing_blobs
            .iter()
            .filter(|hash| match crate::verify::hash_from_str(hash) {
                Some(bare) => {
                    classes
                        .get(&bare)
                        .map(crate::verify::resolve_class)
                        .unwrap_or(crate::verify::RefClass::Body)
                        == crate::verify::RefClass::Body
                }
                None => true,
            })
            .cloned()
            .collect();
        if !missing_body.is_empty() {
            return Err(crate::tools::err_detail!(ReferenceNotFound, format!("缺本体 blob {} 个（首个 {}）⇒ 这张 PNG 会缺一块，不产图；只缺派生 tile 时照常出图", missing_body.len(), missing_body[0] )));
        }
    }
    if width == 0 || height == 0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "区域为空 ⇒ 没有可导出的像素"
        ));
    }
    let asked_width = optional_count(args, "width")?.map(|value| value as u32);
    let asked_height = optional_count(args, "height")?.map(|value| value as u32);
    let max_edge = optional_count(args, "max_edge")?.map(|value| value as u32);
    if max_edge.is_some() && (asked_width.is_some() || asked_height.is_some()) {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "max_edge 与 width/height 二选一 ✓，不要同时给"
        ));
    }
    let (target_w, target_h) = match (asked_width, asked_height, max_edge) {
        (Some(w), Some(h), _) => {
            if w == 0 || h == 0 || w > 16_384 || h > 16_384 || (w as u64) * (h as u64) > 64_000_000 {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    format!("导出尺寸 {w}×{h} 超出安全上限（单边 ≤ 16384，总像素 ≤ 64M）")
                ));
            }
            (w, h)
        }
        (None, None, Some(edge)) if edge > 0 => {
            let longest = width.max(height) as f64;
            let scale = (edge as f64 / longest).min(1.0);
            (
                ((width as f64 * scale).round() as u32).max(1),
                ((height as f64 * scale).round() as u32).max(1),
            )
        }
        (None, None, None) => (width, height),
        _ => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "width 与 height 要一起给 ✓（或改用 max_edge）"
            ))
        }
    };
    let deterministic = args
        .get("deterministic")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if deterministic && (target_w != width || target_h != height) {
        crate::tools::bail_invalid!("deterministic 模式不做缩放：源 {}×{}，目标 {target_w}×{target_h} ⇒ 请去掉 width/height/max_edge（缩放是逐行浮点重采样，是最可能的非确定源）", width, height );
    }
    let filter = if deterministic {
        yanshi_core::resample::ResampleFilter::Nearest
    } else {
        match optional_str(args, "filter").as_deref() {
            None | Some("bilinear") => yanshi_core::resample::ResampleFilter::Bilinear,
            Some("nearest") => yanshi_core::resample::ResampleFilter::Nearest,
            Some(other) => {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    format!("未知缩放算法 {other} ✓（可用 nearest / bilinear）")
                ))
            }
        }
    };
    let scaled = if target_w == width && target_h == height {
        pixels
    } else {
        let resample_started = std::time::Instant::now();
        let resampled = yanshi_core::resample::resample_rgba(
            &pixels, width, height, target_w, target_h, filter,
        );
        ctx.time(Phase::Render, resample_started);
        resampled.ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("缩放失败 ✓（{width}×{height} ⇒ {target_w}×{target_h}）")
            )
        })?
    };
    let format = match optional_str(args, "format").as_deref() {
        None | Some("png") | Some("PNG") => "png",
        Some("jpeg") | Some("jpg") | Some("JPEG") | Some("JPG") => "jpeg",
        Some(other) => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("未知导出格式 {other} ⇒ 支持 png / jpeg")
            ))
        }
    };
    let quality = optional_count(args, "quality")?.unwrap_or(90).clamp(1, 100) as u8;
    let png_started = std::time::Instant::now();
    let png = if format == "jpeg" {
        let mut rgb = Vec::with_capacity((target_w as usize) * (target_h as usize) * 3);
        for px in scaled.chunks_exact(4) {
            let a = u32::from(px[3]);
            if a == 255 {
                rgb.extend_from_slice(&px[..3]);
            } else if a == 0 {
                rgb.extend_from_slice(&[255, 255, 255]);
            } else {
                let bg = 255 * (255 - a) + 127;
                let r = u32::from(px[0]) * a + bg;
                let g = u32::from(px[1]) * a + bg;
                let b = u32::from(px[2]) * a + bg;
                rgb.push(((r + 1 + (r >> 8)) >> 8) as u8);
                rgb.push(((g + 1 + (g >> 8)) >> 8) as u8);
                rgb.push(((b + 1 + (b >> 8)) >> 8) as u8);
            }
        }
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        enc.encode(&rgb, target_w, target_h, image::ExtendedColorType::Rgb8)
            .map_err(|error| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("JPEG 编码失败（{target_w}×{target_h}）：{error}")
                )
            })?;
        out
    } else {
        yanshi_render::png::encode_png(target_w, target_h, &scaled).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("PNG 编码失败 ✓（{target_w}×{target_h} 不可用 ⇒ 请给一个合理尺寸）")
            )
        })?
    };
    ctx.time(Phase::Png, png_started);
    let covers_frame = region.x <= 0.0
        && region.y <= 0.0
        && region.w
            >= ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|document| document.state().width as f64)
                .unwrap_or(f64::MAX)
        && region.h
            >= ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|document| document.state().height as f64)
                .unwrap_or(f64::MAX);
    std::fs::write(&path, &png).map_err(|error| {
        crate::tools::err_detail!(
            InvalidArgument,
            format!("写文件失败：{} ⇒ {error}", path.display())
        )
    })?;
    if format == "png" && covers_frame && lod == 0 && target_w == width && target_h == height {
        let _ = ctx.workspace.cache_full_frame_png(&ctx.doc_id, &png);
    }
    let (head_seq, rendered_seq) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.head_seq(), document.render_watermark()))
        .unwrap_or((0, 0));
    delete_on_failure.disarm();
    let mut export_value = json!({
        "path": path,
        "format": format,
        "width": target_w,
        "height": target_h,
        "bytes": png.len(),
        "sha256": yanshi_core::BlobHash::from_bytes(&png).to_string(),
        "source_width": width,
        "source_height": height,
        "lod": lod,
        "scaled": target_w != width || target_h != height || lod > 0,
        "head_seq": head_seq,
        "preview_watermark": rendered_seq,
        "rendered_seq": rendered_seq,
        "preview_watermark_note": "预览水位（preview/thumbnail 渲染进度），与本次导出完整性无关；export_png 总是从原子同步重渲，导出图完整。rendered_seq 是 preview_watermark 的旧名别名，值相同。",
        "rendered_seq_note": "预览水位（preview/thumbnail 渲染进度），与本次导出完整性无关；export_png 总是从原子同步重渲，导出图完整。rendered_seq 是 preview_watermark 的旧名别名，值相同。",

        "warnings": render_warnings,
    });
    if export_wants_image {
        let cap = export_explicit_max_px.unwrap_or(RETURN_IMAGE_DEFAULT_MAX_PX);
        match encode_image_capped(&scaled, target_w, target_h, cap) {
            Some((capped, capped_w, capped_h, capped_scaled)) => {
                export_value["image"] = json!({
                    "mime_type": "image/png",
                    "data": crate::base64::encode(&capped),
                    "width": capped_w,
                    "height": capped_h,
                });
                if capped_scaled {
                    export_value["scaled_from"] = json!([target_w, target_h]);
                    export_value["scaled_note"] = json!(format!(
                        "导出图 {}×{} 超过 max_px={}，内嵌图已自动缩小到 {}×{}；落盘文件仍是原尺寸",
                        target_w, target_h, cap, capped_w, capped_h
                    ));
                }
            }
            None => {
                export_value["image_omitted"] = json!(true);
                export_value["image_omitted_reason"] =
                    json!("内嵌图的缩放或编码失败，未内嵌 base64；落盘文件不受影响");
            }
        }
    }
    Ok(export_value)
}

fn xml_escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

struct TextProvenance {
    /// 文本内容。
    text: String,
    /// 请求的族名（`data-yanshi-font` ✓）。
    font: String,
    /// SVG 用的有效字号（`size × upem ／ 行高` ✓）。
    font_size_svg: f64,
    /// 锚名（`start`／`middle`／`end` ⇒ `text-anchor` ✓）。
    anchor: String,
    /// 基线锚点 x（文档坐标 ✓）。
    baseline_x: f64,
    /// 基线锚点 y（文档坐标 ✓）。
    baseline_y: f64,
    /// sRGB 颜色（`[r,g,b,a]`，0–255 ✓）。
    color_rgba: [u8; 4],
    /// 子集 blob 哈希（`sha256:<hex>` ✓；`None` ⇒ 无子集、回退位图 ✓）。
    subset_blob: Option<String>,
    /// draw 时记下的回退原因（`font_license_unknown`／`subset_too_large`／
    fallback_reason: Option<String>,
}

enum TextProvenanceState {
    /// 无溯源 ⇒ 普通位图（不计数 ✓）。
    Absent,
    /// 有溯源但缺关键字段 ⇒ 回退位图（原因码 ✓）。
    Broken(&'static str),
    /// 可用 ⇒ 出真 `<text>` ✓。
    Usable(TextProvenance),
}

fn classify_text_provenance(data: &Value) -> TextProvenanceState {
    use TextProvenanceState::{Absent, Broken, Usable};
    let Some(prov) = data.get("text_provenance") else {
        return Absent;
    };
    if prov.is_null() {
        return Absent;
    }
    let Some(text) = prov.get("text").and_then(Value::as_str) else {
        return Broken("provenance_incomplete");
    };
    let Some(font_size_svg) = prov.get("font_size_svg").and_then(Value::as_f64) else {
        return Broken("provenance_incomplete");
    };
    let Some(anchor) = prov.get("anchor").and_then(Value::as_str) else {
        return Broken("provenance_incomplete");
    };
    if !matches!(anchor, "start" | "middle" | "end") {
        return Broken("provenance_incomplete");
    }
    let Some(baseline) = prov.get("baseline") else {
        return Broken("provenance_incomplete");
    };
    let (Some(baseline_x), Some(baseline_y)) = (
        baseline.get("x").and_then(Value::as_f64),
        baseline.get("y").and_then(Value::as_f64),
    ) else {
        return Broken("provenance_incomplete");
    };
    let color_rgba = prov
        .get("color_rgba")
        .and_then(Value::as_array)
        .map(|arr| {
            let mut rgba = [0u8; 4];
            for (i, slot) in rgba.iter_mut().enumerate() {
                *slot = arr.get(i).and_then(Value::as_u64).unwrap_or(0) as u8;
            }
            rgba
        })
        .unwrap_or([0, 0, 0, 255]);
    Usable(TextProvenance {
        text: text.to_owned(),
        font: prov
            .get("font")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        font_size_svg,
        anchor: anchor.to_owned(),
        baseline_x,
        baseline_y,
        color_rgba,
        subset_blob: prov
            .get("subset_blob")
            .and_then(Value::as_str)
            .map(str::to_owned),
        fallback_reason: prov
            .get("fallback_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn subset_family_name(subset_blob: &str) -> Option<String> {
    let hex = subset_blob.strip_prefix("sha256:")?;
    if hex.len() < 8 || !hex.chars().take(8).all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("Yanshi-{}", &hex[..8]))
}

fn font_face_def(family: &str, subset_base64: &str) -> String {
    format!(
        "<style>@font-face{{font-family:\"{family}\";src:url(data:font/ttf;base64,{subset_base64}) format('truetype');}}</style>"
    )
}

enum SvgNode {
    /// 矢量填充路径（一笔的一层 ✓）。
    Path {
        /// `d` 属性（相对命令、定点坐标 ✓）。
        d: String,
        /// `#rrggbb` 填充色。
        fill: String,
        /// `fill-opacity`（已含 α_eff ✓；恰为 1 时序列化时省略 ✓）。
        fill_opacity: f64,
        /// CSS 混合模式（`None` = normal ⇒ 不写 ✓）。
        blend: Option<&'static str>,
    },
    /// 原生形状元素（rect/ellipse/polygon 的完整标记 ✓）。
    Shape {
        /// 元素标记（不含缩进）。
        markup: String,
    },
    /// 位图回退图（紧凑包围盒 PNG、base64 内联 ✓）。
    Image {
        /// 左上角 x（文档坐标）。
        x: i64,
        /// 左上角 y。
        y: i64,
        /// 宽（像素）。
        w: u32,
        /// 高（像素）。
        h: u32,
        /// base64 PNG。
        png_base64: String,
        /// CSS 混合模式（图层级回退时用 ✓）。
        blend: Option<&'static str>,
    },
    /// 真文本（`draw_text` 真字体路径的溯源对象 ✓；子集已嵌进 `<defs>` 的 `@font-face` ✓）。
    Text {
        /// 锚点 x（文档坐标 ✓）。
        x: f64,
        /// 基线 y（文档坐标 ✓）。
        y: f64,
        /// 有效字号（`size × upem ／ 行高` ✓）。
        font_size: f64,
        /// `text-anchor`（`start`／`middle`／`end` ✓）。
        anchor: String,
        /// `#rrggbb` 填充色（sRGB ✓）。
        fill: String,
        /// `fill-opacity`（恰为 1 时省略 ✓，与 Path 同规则 ✓）。
        fill_opacity: f64,
        /// `@font-face` 的族名（`Yanshi-<sha8>` ✓）。
        font_family: String,
        /// 请求的族名（`data-yanshi-font` ✓）。
        font_name: String,
        /// 子集 blob 哈希（`data-yanshi-subset` ✓）。
        subset_hash: String,
        /// 文本内容（序列化时转义 ✓）。
        text: String,
    },
    /// 图层组（`isolation:isolate` ✓ + 图层不透明度/混合 ✓）。
    Group {
        /// 组不透明度（恰为 1 时省略 ✓）。
        opacity: f64,
        /// CSS 混合模式。
        blend: Option<&'static str>,
        /// 子节点（绘制序 ✓）。
        children: Vec<SvgNode>,
    },
    /// 被橡皮掩码的组（掩码定义在节点里、序列化时统一收进 `<defs>` ✓）。
    Masked {
        /// `<mask>` 定义全文。
        def: String,
        /// 掩码 id（`url(#…)` 引用 ✓）。
        mask_id: String,
        /// 被掩码的子节点。
        children: Vec<SvgNode>,
    },
}

fn svg_write_node(node: &SvgNode, out: &mut String, defs: &mut Vec<String>) {
    use yanshi_render::svg::fmt_num;
    match node {
        SvgNode::Path {
            d,
            fill,
            fill_opacity,
            blend,
        } => {
            out.push_str("<path d=\"");
            out.push_str(d);
            out.push_str("\" fill=\"");
            out.push_str(fill);
            out.push('"');
            if *fill_opacity < 0.9995 {
                out.push_str(" fill-opacity=\"");
                out.push_str(&fmt_num(*fill_opacity));
                out.push('"');
            }
            if let Some(blend) = blend {
                out.push_str(" style=\"mix-blend-mode:");
                out.push_str(blend);
                out.push('"');
            }
            out.push_str("/>");
        }
        SvgNode::Shape { markup } => out.push_str(markup),
        SvgNode::Image {
            x,
            y,
            w,
            h,
            png_base64,
            blend,
        } => {
            out.push_str("<image x=\"");
            out.push_str(&x.to_string());
            out.push_str("\" y=\"");
            out.push_str(&y.to_string());
            out.push_str("\" width=\"");
            out.push_str(&w.to_string());
            out.push_str("\" height=\"");
            out.push_str(&h.to_string());
            out.push_str("\" href=\"data:image/png;base64,");
            out.push_str(png_base64);
            out.push_str("\" xlink:href=\"data:image/png;base64,");
            out.push_str(png_base64);
            out.push('"');
            if let Some(blend) = blend {
                out.push_str(" style=\"mix-blend-mode:");
                out.push_str(blend);
                out.push('"');
            }
            out.push_str("/>");
        }
        SvgNode::Text {
            x,
            y,
            font_size,
            anchor,
            fill,
            fill_opacity,
            font_family,
            font_name,
            subset_hash,
            text,
        } => {
            out.push_str("<text x=\"");
            out.push_str(&fmt_num(*x));
            out.push_str("\" y=\"");
            out.push_str(&fmt_num(*y));
            out.push_str("\" font-size=\"");
            out.push_str(&fmt_num(*font_size));
            out.push_str("\" text-anchor=\"");
            out.push_str(anchor);
            out.push_str("\" font-family=\"");
            out.push_str(&xml_escape_text(font_family));
            out.push_str("\" fill=\"");
            out.push_str(fill);
            out.push('"');
            if *fill_opacity < 0.9995 {
                out.push_str(" fill-opacity=\"");
                out.push_str(&fmt_num(*fill_opacity));
                out.push('"');
            }
            out.push_str(" data-yanshi-font=\"");
            out.push_str(&xml_escape_text(font_name));
            out.push_str("\" data-yanshi-subset=\"");
            out.push_str(&xml_escape_text(subset_hash));
            out.push_str("\">");
            out.push_str(&xml_escape_text(text));
            out.push_str("</text>");
        }
        SvgNode::Group {
            opacity,
            blend,
            children,
        } => {
            out.push_str("<g style=\"isolation:isolate");
            if let Some(blend) = blend {
                out.push_str(";mix-blend-mode:");
                out.push_str(blend);
            }
            out.push('"');
            if *opacity < 0.9995 {
                out.push_str(" opacity=\"");
                out.push_str(&fmt_num(*opacity));
                out.push('"');
            }
            out.push('>');
            for child in children {
                svg_write_node(child, out, defs);
            }
            out.push_str("</g>");
        }
        SvgNode::Masked {
            def,
            mask_id,
            children,
        } => {
            defs.push(def.clone());
            out.push_str("<g mask=\"url(#");
            out.push_str(mask_id);
            out.push_str(")\">");
            for child in children {
                svg_write_node(child, out, defs);
            }
            out.push_str("</g>");
        }
    }
}

#[derive(Default)]
struct SvgCounts {
    layers_total: u32,
    layers_exported: u32,
    layers_invisible: u32,
    layers_rasterized: u32,
    strokes_vector: u32,
    /// 原生矢量图层的笔触直出数（路线甲 ✓；与事后转矢量的 `strokes_vector` 分开记账）。
    strokes_vector_native: u32,
    strokes_double_layered: u32,
    strokes_raster: u32,
    strokes_empty: u32,
    shapes_vector: u32,
    images_embedded: u32,
    /// 出真 `<text>` 的文本对象数（设计 §4.1 ✓）。
    texts_vector: u32,
    /// 有溯源但回退位图的文本对象数（原因见 `raster_reasons` ✓）。
    texts_raster_fallback: u32,
    /// builtin 文本对象数（继续走 raster `<image>` ✓，本轮不进 Text 臂 ✓）。
    texts_builtin_raster: u32,
    erases_masked: u32,
    layers_collapsed: u32,
    objects_unsupported: u32,
    instances_unresolved: u32,
    validate_failed: u32,
    /// `flatten_opacity` 下**累积压平成功**的笔触数（2026-10-21 Q1 ✓）。
    strokes_flattened: u32,
    /// `flatten_opacity` 下压平成功的形状数（2026-10-21 Q1 ✓）。
    shapes_flattened: u32,
    /// backdrop 异质（通道跨度 > 4/255）⇒ 拒绝单色压平、回退位图的对象数
    flatten_heterogeneous_raster: u32,
    /// 想压平但资格不成立（图层组非 plain／backdrop 不可信／取不到）的
    flatten_skipped: u32,
    /// **半透明描边压不了**（描边骑在边缘上 ⇒ 两个 backdrop ⇒ 压成单色必错一半 ⇒ 不压、只计数）
    flatten_stroke_skipped: u32,
    raster_reasons: std::collections::BTreeMap<&'static str, u32>,
}

impl SvgCounts {
    fn note_reason(&mut self, reason: &'static str) {
        *self.raster_reasons.entry(reason).or_insert(0) += 1;
    }
}

fn svg_image_node(rx: i64, ry: i64, w: u32, h: u32, rgba: &[u8]) -> Option<SvgNode> {
    let (w_us, h_us) = (w as usize, h as usize);
    if rgba.len() < w_us * h_us * 4 {
        return None;
    }
    let (mut min_x, mut min_y) = (w, h);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            if rgba[(y as usize * w_us + x as usize) * 4 + 3] > 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    let (cw, ch) = (max_x - min_x + 1, max_y - min_y + 1);
    let mut cropped = Vec::with_capacity((cw * ch * 4) as usize);
    for y in min_y..=max_y {
        let start = (y as usize * w_us + min_x as usize) * 4;
        cropped.extend_from_slice(&rgba[start..start + (cw as usize) * 4]);
    }
    let png = yanshi_render::png::encode_png(cw, ch, &cropped)?;
    Some(SvgNode::Image {
        x: rx + i64::from(min_x),
        y: ry + i64::from(min_y),
        w: cw,
        h: ch,
        png_base64: crate::base64::encode(&png),
        blend: None,
    })
}

const LINEAR_TO_SRGB_ACCEL_BINS: usize = 4096;

#[inline]
fn linear_to_srgb_u8_exact(v: f32) -> u8 {
    (yanshi_render::color::linear_to_srgb(v) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Exact monotonic acceleration table for `linear_to_srgb_u8_exact`:
/// bucket `b` stores `>= 0` when every `f32` mapping to `b` rounds to the exact
/// same `u8`, and `-1` only on the ~6% of buckets straddling a `k + 0.5` boundary.
fn linear_to_srgb_u8_accel() -> &'static [i16; LINEAR_TO_SRGB_ACCEL_BINS] {
    static LUT: std::sync::OnceLock<[i16; LINEAR_TO_SRGB_ACCEL_BINS]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        const SCALE: f64 = (LINEAR_TO_SRGB_ACCEL_BINS - 1) as f64;
        std::array::from_fn(|b| {
            let lo_f = (b as f64 / SCALE) as f32;
            let x_min = if b == 0 {
                0.0
            } else {
                f32::from_bits(lo_f.to_bits().saturating_sub(1))
            };
            let hi_f = (((b + 1).min(LINEAR_TO_SRGB_ACCEL_BINS - 1)) as f64 / SCALE) as f32;
            let x_max = if b + 1 >= LINEAR_TO_SRGB_ACCEL_BINS {
                1.0
            } else {
                f32::from_bits(hi_f.to_bits() + 1)
            };
            let v_lo = linear_to_srgb_u8_exact(x_min);
            let v_hi = linear_to_srgb_u8_exact(x_max);
            if v_lo == v_hi {
                i16::from(v_lo)
            } else {
                -1
            }
        })
    })
}

#[inline]
fn linear_to_srgb_u8_fast_exact(accel: &[i16; LINEAR_TO_SRGB_ACCEL_BINS], v: f32) -> u8 {
    if v <= 0.0 {
        return 0;
    }
    if v >= 1.0 {
        return 255;
    }
    let b = (v * (LINEAR_TO_SRGB_ACCEL_BINS - 1) as f32) as usize;
    let entry = accel[b.min(LINEAR_TO_SRGB_ACCEL_BINS - 1)];
    if entry >= 0 {
        entry as u8
    } else {
        linear_to_srgb_u8_exact(v)
    }
}

#[inline]
fn srgb_over_px_with_tables(
    decode: &[f32; 256],
    accel: &[i16; LINEAR_TO_SRGB_ACCEL_BINS],
    fg: [u8; 4],
    bg: [u8; 4],
) -> [u8; 4] {
    if fg[3] == 255 {
        return fg;
    }
    let fa = f32::from(fg[3]) / 255.0;
    let ba = f32::from(bg[3]) / 255.0;
    let inv_fa = 1.0 - fa;
    let out_a = fa + ba * inv_fa;
    if out_a <= 1e-6 {
        return [0, 0, 0, 0];
    }
    let r = (decode[fg[0] as usize] * fa + decode[bg[0] as usize] * inv_fa) / out_a;
    let g = (decode[fg[1] as usize] * fa + decode[bg[1] as usize] * inv_fa) / out_a;
    let b = (decode[fg[2] as usize] * fa + decode[bg[2] as usize] * inv_fa) / out_a;
    [
        linear_to_srgb_u8_fast_exact(accel, r),
        linear_to_srgb_u8_fast_exact(accel, g),
        linear_to_srgb_u8_fast_exact(accel, b),
        (out_a * 255.0).round() as u8,
    ]
}

fn composite_layer_into_below(
    below: &mut [[u8; 4]],
    canvas: (usize, usize),
    origin: (i64, i64),
    img_w: usize,
    img_h: usize,
    rgba: &[u8],
    opacity: f32,
) {
    if img_w == 0 || img_h == 0 || canvas.0 == 0 || canvas.1 == 0 {
        return;
    }
    let row_start = (-origin.1).max(0) as usize;
    let row_end = img_h.min((canvas.1 as i64 - origin.1).max(0) as usize);
    let col_start = (-origin.0).max(0) as usize;
    let col_end = img_w.min((canvas.0 as i64 - origin.0).max(0) as usize);
    if row_start >= row_end || col_start >= col_end {
        return;
    }
    let decode = yanshi_render::color::srgb_decode_table();
    let accel = linear_to_srgb_u8_accel();
    let opacity_lut: [u8; 256] =
        std::array::from_fn(|a| (a as f32 * opacity).round().clamp(0.0, 255.0) as u8);
    for row in row_start..row_end {
        let dy = (origin.1 + row as i64) as usize;
        let dst_row = dy * canvas.0;
        let src_row = row * img_w;
        for col in col_start..col_end {
            let src = (src_row + col) * 4;
            if src + 4 > rgba.len() {
                return;
            }
            let raw_a = rgba[src + 3];
            if raw_a == 0 {
                continue;
            }
            let fg = [
                rgba[src],
                rgba[src + 1],
                rgba[src + 2],
                opacity_lut[raw_a as usize],
            ];
            let idx = dst_row + (origin.0 + col as i64) as usize;
            below[idx] = srgb_over_px_with_tables(decode, accel, fg, below[idx]);
        }
    }
}

enum BackdropAssessment {
    /// 均质（支撑集下方各通道跨度 ≤ 4/255 ✓）：linear 空间的均值色。
    Homogeneous([f32; 3]),
    /// 异质 ⇒ 不许单色压平（调用方回退位图并计数 ✓）。
    Heterogeneous,
    /// 取不到（子集渲染失败／无有效支撑像素）⇒ 调用方不压平并计数 ✓。
    Unavailable,
}

#[allow(clippy::too_many_arguments)]
fn assess_backdrop(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    prior: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    region: yanshi_core::Bbox,
    support: &[(i64, i64)],
    below: &[[u8; 4]],
    canvas: (usize, usize),
) -> BackdropAssessment {
    let (img_w, img_h, rgba) =
        match ctx
            .workspace
            .render_layer_objects_subset(&ctx.doc_id, region, layer_id, prior)
        {
            Ok(img) => img,
            Err(_) => return BackdropAssessment::Unavailable,
        };
    let (rx, ry) = (region.x as i64, region.y as i64);
    let decode = yanshi_render::color::srgb_decode_table();
    let accel = linear_to_srgb_u8_accel();
    let mut sum = [0.0f32; 3];
    let mut count = 0usize;
    let mut mins = [255u8; 3];
    let mut maxs = [0u8; 3];
    for &(x, y) in support {
        let (lx, ly) = (x - rx, y - ry);
        if lx < 0 || ly < 0 || lx >= img_w as i64 || ly >= img_h as i64 {
            continue;
        }
        if x < 0 || y < 0 || x >= canvas.0 as i64 || y >= canvas.1 as i64 {
            continue;
        }
        let src = ((ly as usize) * (img_w as usize) + (lx as usize)) * 4;
        if src + 4 > rgba.len() {
            continue;
        }
        let fg = [rgba[src], rgba[src + 1], rgba[src + 2], rgba[src + 3]];
        let px = srgb_over_px_with_tables(
            decode,
            accel,
            fg,
            below[(y as usize) * canvas.0 + (x as usize)],
        );
        count += 1;
        for ch in 0..3 {
            sum[ch] += decode[px[ch] as usize];
            mins[ch] = mins[ch].min(px[ch]);
            maxs[ch] = maxs[ch].max(px[ch]);
        }
    }
    if count == 0 {
        return BackdropAssessment::Unavailable;
    }
    let spread = (0..3)
        .map(|ch| f64::from(maxs[ch] - mins[ch]))
        .fold(0.0f64, f64::max);
    if spread > 4.0 {
        return BackdropAssessment::Heterogeneous;
    }
    BackdropAssessment::Homogeneous([
        sum[0] / count as f32,
        sum[1] / count as f32,
        sum[2] / count as f32,
    ])
}

pub(super) fn write_export_svg(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_render::svg as svgx;
    let path = guarded_output_path(ctx, &require_str(args, "path")?)?;
    let validate = args
        .get("validate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let document = crate::tools::open_doc(ctx)?;
    let state = document.state().clone();
    let (canvas_w, canvas_h) = (state.width, state.height);
    if canvas_w == 0 || canvas_h == 0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "画布尺寸为 0 ⇒ 没有可导出的内容"
        ));
    }
    let canvas = (canvas_w, canvas_h);
    let flatten_requested = args
        .get("flatten_opacity")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let background_bytes: Option<(u64, u64, u64, u64)> = match (
        state.background.get("r").and_then(Value::as_u64),
        state.background.get("g").and_then(Value::as_u64),
        state.background.get("b").and_then(Value::as_u64),
    ) {
        (Some(r), Some(g), Some(b)) => Some((
            r.min(255),
            g.min(255),
            b.min(255),
            state
                .background
                .get("a")
                .and_then(Value::as_u64)
                .unwrap_or(255),
        )),
        _ => None,
    };
    let flatten_active = flatten_requested && background_bytes.is_some_and(|(_, _, _, a)| a == 255);
    let flatten_opacity = flatten_active;
    let mut flatten_stroke_warned = false;
    let mut below: Vec<[u8; 4]> = vec![
        background_bytes.map_or([0, 0, 0, 0], |(r, g, b, a)| {
            [r as u8, g as u8, b as u8, a as u8]
        });
        (canvas_w as usize) * (canvas_h as usize)
    ];
    let mut backdrop_exact = true;
    let mut counts = SvgCounts::default();
    let mut mask_seq = 0usize;
    let mut root_children: Vec<SvgNode> = Vec::new();
    let mut font_faces: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut text_fallback_warnings: Vec<String> = Vec::new();

    if let (Some(r), Some(g), Some(b)) = (
        state.background.get("r").and_then(Value::as_u64),
        state.background.get("g").and_then(Value::as_u64),
        state.background.get("b").and_then(Value::as_u64),
    ) {
        let a = state
            .background
            .get("a")
            .and_then(Value::as_u64)
            .unwrap_or(255);
        if a > 0 {
            let hex = format!("#{:02x}{:02x}{:02x}", r.min(255), g.min(255), b.min(255));
            let mut markup =
                format!("<rect width=\"{canvas_w}\" height=\"{canvas_h}\" fill=\"{hex}\"");
            if a < 255 {
                markup.push_str(&format!(
                    " fill-opacity=\"{}\"",
                    svgx::fmt_num(a as f64 / 255.0)
                ));
            }
            markup.push_str("/>");
            root_children.push(SvgNode::Shape { markup });
        }
    }

    let mut layers: Vec<&yanshi_core::Layer> = state
        .layers
        .values()
        .filter(|layer| !layer.is_deleted())
        .collect();
    layers.sort_by(|a, b| (a.z_index, &a.id).cmp(&(b.z_index, &b.id)));
    counts.layers_total = layers.len() as u32;

    for layer in layers {
        if !layer.visible {
            counts.layers_invisible += 1;
            continue;
        }
        let full_region =
            yanshi_core::Bbox::new(0.0, 0.0, f64::from(canvas_w), f64::from(canvas_h));
        let layer_blend = svgx::blend_css_name(&layer.blend_mode);
        let whole_layer_raster = layer_blend.is_none()
            || layer.mask_id.is_some()
            || layer.clipping_mask
            || layer.layer_type == yanshi_core::LayerType::Mask;
        if whole_layer_raster {
            let keep_all: std::collections::BTreeSet<yanshi_core::ObjectId> = state
                .objects_in_layer(&layer.id)
                .iter()
                .map(|object| object.id.clone())
                .collect();
            let (w, h, rgba) = ctx.workspace.render_layer_objects_subset(
                &ctx.doc_id,
                full_region,
                &layer.id,
                &keep_all,
            )?;
            if let Some(node) = svg_image_node(0, 0, w, h, &rgba) {
                counts.images_embedded += 1;
                counts.layers_rasterized += 1;
                counts.layers_exported += 1;
                root_children.push(SvgNode::Group {
                    opacity: layer.opacity,
                    blend: None,
                    children: vec![node],
                });
                if flatten_active && backdrop_exact {
                    let plain = layer_blend == Some("normal")
                        && layer.mask_id.is_none()
                        && !layer.clipping_mask
                        && layer.layer_type != yanshi_core::LayerType::Mask;
                    if plain {
                        composite_layer_into_below(
                            &mut below,
                            (canvas_w as usize, canvas_h as usize),
                            (0, 0),
                            w as usize,
                            h as usize,
                            &rgba,
                            layer.opacity as f32,
                        );
                    } else {
                        backdrop_exact = false;
                    }
                }
            } else {
                counts.layers_rasterized += 1;
            }
            continue;
        }
        let layer_blend_css = layer_blend.filter(|name| *name != "normal");

        let objects = state.objects_in_layer(&layer.id);
        let mut nodes: Vec<SvgNode> = Vec::new();
        let mut pending: Vec<usize> = Vec::new(); // objects 下标（位图段 ✓）

        macro_rules! flush_pending {
            () => {
                if !pending.is_empty() {
                    let keep: std::collections::BTreeSet<yanshi_core::ObjectId> =
                        pending.iter().map(|&i| objects[i].id.clone()).collect();
                    let mut region = full_region;
                    let mut acc: Option<yanshi_core::Bbox> = None;
                    for &i in &pending {
                        match yanshi_render::object::object_bbox_in(&state, objects[i]) {
                            Some(b) => {
                                acc = Some(match acc {
                                    None => b,
                                    Some(a) => yanshi_core::Bbox::new(
                                        a.x.min(b.x),
                                        a.y.min(b.y),
                                        (a.x + a.w).max(b.x + b.w) - a.x.min(b.x),
                                        (a.y + a.h).max(b.y + b.h) - a.y.min(b.y),
                                    ),
                                });
                            }
                            None => {
                                acc = None;
                                break;
                            }
                        }
                    }
                    if let Some(b) = acc {
                        let x0 = (b.x - 2.0).floor().max(0.0);
                        let y0 = (b.y - 2.0).floor().max(0.0);
                        let x1 = (b.x + b.w + 2.0).ceil().min(f64::from(canvas_w));
                        let y1 = (b.y + b.h + 2.0).ceil().min(f64::from(canvas_h));
                        region =
                            yanshi_core::Bbox::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0));
                    }
                    let (w, h, rgba) = ctx.workspace.render_layer_objects_subset(
                        &ctx.doc_id,
                        region,
                        &layer.id,
                        &keep,
                    )?;
                    if let Some(node) =
                        svg_image_node(region.x as i64, region.y as i64, w, h, &rgba)
                    {
                        counts.images_embedded += 1;
                        nodes.push(node);
                    }
                    pending.clear();
                }
            };
        }
        macro_rules! text_fallback {
            ($object:expr, $index:expr, $reason:expr) => {{
                let reason: &'static str = $reason;
                counts.texts_raster_fallback += 1;
                counts.note_reason(reason);
                text_fallback_warnings.push(format!(
                    "文本对象 {} 回退位图（原因：{reason}）",
                    $object.id
                ));
                pending.push($index);
            }};
        }
        macro_rules! collapse_through {
            ($upto:expr) => {{
                let upto: usize = $upto;
                let keep: std::collections::BTreeSet<yanshi_core::ObjectId> =
                    objects[..=upto].iter().map(|o| o.id.clone()).collect();
                let (w, h, rgba) = ctx.workspace.render_layer_objects_subset(
                    &ctx.doc_id,
                    full_region,
                    &layer.id,
                    &keep,
                )?;
                nodes.clear();
                pending.clear();
                if let Some(node) = svg_image_node(0, 0, w, h, &rgba) {
                    counts.images_embedded += 1;
                    nodes.push(node);
                }
                counts.layers_collapsed += 1;
            }};
        }

        for (index, object) in objects.iter().enumerate() {
            if !object.visible {
                continue;
            }
            let primitive = if object.object_type == yanshi_core::ObjectType::Instance {
                match yanshi_render::object::resolve_instance(&state, object) {
                    Some((master, transform)) => {
                        yanshi_render::object::transform_primitive(master, &transform)
                    }
                    None => {
                        counts.instances_unresolved += 1;
                        continue;
                    }
                }
            } else {
                yanshi_render::object::transform_primitive(
                    yanshi_render::object::parse_object(object),
                    &object.transform,
                )
            };
            use yanshi_render::object::Primitive as Prim;
            match primitive {
                Prim::Stroke { geometry, brush } => {
                    let appearance =
                        yanshi_render::brush::StrokeAppearance::from_data(&object.data);
                    if yanshi_render::render::object_clip(&state, &layer.id, object).is_some() {
                        counts.strokes_raster += 1;
                        counts.note_reason("selection_clip");
                        pending.push(index);
                        continue;
                    }
                    let native_layer = layer.layer_type == yanshi_core::LayerType::Vector;
                    let exported = if native_layer {
                        yanshi_render::vector::export_stroke_native(
                            &brush,
                            &geometry,
                            &appearance,
                            canvas,
                        )
                    } else {
                        svgx::export_stroke(&brush, &geometry, &appearance, canvas)
                    };
                    match exported {
                        svgx::StrokeExport::Raster { reason } => {
                            counts.strokes_raster += 1;
                            counts.note_reason(reason);
                            pending.push(index);
                        }
                        svgx::StrokeExport::Vector {
                            layers: export_layers,
                            css_blend,
                        } => {
                            if export_layers.is_empty() {
                                counts.strokes_empty += 1;
                                continue;
                            }
                            if validate {
                                let refs: Vec<(&[svgx::FittedContour], f64)> = export_layers
                                    .iter()
                                    .map(|l| (l.contours.as_slice(), l.fill_opacity))
                                    .collect();
                                let metrics = svgx::validate_stroke(
                                    &brush,
                                    &geometry,
                                    Some(&appearance),
                                    canvas,
                                    &refs,
                                );
                                let failed =
                                    metrics.as_ref().is_some_and(|metrics| !metrics.passes());
                                if failed {
                                    counts.strokes_raster += 1;
                                    counts.validate_failed += 1;
                                    counts.note_reason("validate_failed");
                                    if std::env::var("YANSHI_SVG_VALIDATE_PROBE").as_deref()
                                        == Ok("1")
                                    {
                                        if let Some(m) = &metrics {
                                            eprintln!(
                                                "[svg-validate] 回退：e_interior={:.4}（线 0.12）\
                                                 ｜e_geom={:.4}（线 0.15）｜normal_p95={:.4}（线 {:.2}）\
                                                 ｜radius={:.2}｜e_support={:.4}",
                                                m.e_interior,
                                                m.e_geom,
                                                m.normal_p95,
                                                (0.08 * m.radius).max(0.35),
                                                m.radius,
                                                m.e_support
                                            );
                                        }
                                    }
                                    pending.push(index);
                                    continue;
                                }
                            }
                            flush_pending!();
                            let fill_linear = [brush.color[0], brush.color[1], brush.color[2]];
                            let fill = svgx::srgb_hex(fill_linear);
                            if export_layers.len() > 1 {
                                counts.strokes_double_layered += 1;
                            }
                            let mut flat_backdrop: Option<[f32; 3]> = None;
                            let wants_flatten = flatten_opacity
                                && export_layers.iter().any(|l| l.fill_opacity < 0.9995);
                            if wants_flatten {
                                if layer.opacity < 0.9995
                                    || layer_blend_css.is_some()
                                    || css_blend.is_some_and(|name| name != "normal")
                                    || !backdrop_exact
                                {
                                    counts.flatten_skipped += 1;
                                } else {
                                    let assessment = (|| {
                                        let Some((buffer, (x0, y0, bw, bh))) =
                                            svgx::render_stroke_buffer(
                                                &brush,
                                                &geometry,
                                                Some(&appearance),
                                                canvas,
                                            )
                                        else {
                                            return BackdropAssessment::Unavailable;
                                        };
                                        let mut support: Vec<(i64, i64)> = Vec::new();
                                        for yy in 0..bh {
                                            for xx in 0..bw {
                                                if buffer.pixel(xx, yy)[3] > 0.05 {
                                                    support.push((
                                                        x0 + i64::from(xx),
                                                        y0 + i64::from(yy),
                                                    ));
                                                }
                                            }
                                        }
                                        if support.is_empty() {
                                            return BackdropAssessment::Unavailable;
                                        }
                                        let region = yanshi_core::Bbox::new(
                                            x0 as f64,
                                            y0 as f64,
                                            f64::from(bw),
                                            f64::from(bh),
                                        );
                                        let prior: std::collections::BTreeSet<
                                            yanshi_core::ObjectId,
                                        > = objects[..index].iter().map(|o| o.id.clone()).collect();
                                        assess_backdrop(
                                            ctx,
                                            &layer.id,
                                            &prior,
                                            region,
                                            &support,
                                            &below,
                                            (canvas_w as usize, canvas_h as usize),
                                        )
                                    })();
                                    match assessment {
                                        BackdropAssessment::Homogeneous(mean) => {
                                            flat_backdrop = Some(mean);
                                        }
                                        BackdropAssessment::Heterogeneous => {
                                            counts.strokes_raster += 1;
                                            counts.flatten_heterogeneous_raster += 1;
                                            counts.note_reason("flatten_heterogeneous_backdrop");
                                            pending.push(index);
                                            continue;
                                        }
                                        BackdropAssessment::Unavailable => {
                                            counts.flatten_skipped += 1;
                                        }
                                    }
                                }
                            }
                            let mut a_cum = 0.0f64;
                            for export_layer in &export_layers {
                                let (fill_out, opacity_out) =
                                    if let Some(backdrop_lin) = flat_backdrop {
                                        a_cum = 1.0
                                            - (1.0 - a_cum)
                                                * (1.0 - export_layer.fill_opacity.clamp(0.0, 1.0));
                                        let a = a_cum as f32;
                                        let mixed = [
                                            fill_linear[0] * a + backdrop_lin[0] * (1.0 - a),
                                            fill_linear[1] * a + backdrop_lin[1] * (1.0 - a),
                                            fill_linear[2] * a + backdrop_lin[2] * (1.0 - a),
                                        ];
                                        (svgx::srgb_hex(mixed), 1.0)
                                    } else {
                                        (fill.clone(), export_layer.fill_opacity)
                                    };
                                nodes.push(SvgNode::Path {
                                    d: svgx::contours_path_data(&export_layer.contours),
                                    fill: fill_out,
                                    fill_opacity: opacity_out,
                                    blend: css_blend.filter(|name| *name != "normal"),
                                });
                            }
                            if native_layer {
                                counts.strokes_vector_native += 1;
                            } else {
                                counts.strokes_vector += 1;
                            }
                            if flat_backdrop.is_some() {
                                counts.strokes_flattened += 1;
                            }
                        }
                    }
                }
                Prim::Shape {
                    kind,
                    bbox,
                    points,
                    subpaths,
                    fill_rule,
                    has_fill,
                    color,
                    stroke_width,
                    stroke_color,
                    feather,
                    texture,
                } => {
                    if feather > 0.0 || texture.is_some() {
                        pending.push(index);
                        continue;
                    }
                    flush_pending!();
                    let shape_alpha = f64::from(color[3]);
                    let mut shape_backdrop: Option<[f32; 3]> = None;
                    let mut shape_raster_fallback = false;
                    if flatten_opacity && has_fill && shape_alpha < 0.9995 {
                        if layer.opacity < 0.9995 || layer_blend_css.is_some() || !backdrop_exact {
                            counts.flatten_skipped += 1;
                        } else {
                            let mut support: Vec<(i64, i64)> = Vec::new();
                            let step_x = (bbox.w / 40.0).max(1.0);
                            let step_y = (bbox.h / 40.0).max(1.0);
                            let (cx, cy) = (bbox.x + bbox.w / 2.0, bbox.y + bbox.h / 2.0);
                            let mut sy = bbox.y + step_y * 0.5;
                            while sy < bbox.y + bbox.h {
                                let mut sx = bbox.x + step_x * 0.5;
                                while sx < bbox.x + bbox.w {
                                    let inside = match kind {
                                        yanshi_render::object::ShapeKind::Ellipse => {
                                            let dx = (sx - cx) / (bbox.w / 2.0).max(1e-6);
                                            let dy = (sy - cy) / (bbox.h / 2.0).max(1e-6);
                                            dx * dx + dy * dy <= 1.0
                                        }
                                        _ => true,
                                    };
                                    if inside {
                                        support.push((sx.floor() as i64, sy.floor() as i64));
                                    }
                                    sx += step_x;
                                }
                                sy += step_y;
                            }
                            let rx0 = (bbox.x - 2.0).floor().max(0.0);
                            let ry0 = (bbox.y - 2.0).floor().max(0.0);
                            let rx1 = (bbox.x + bbox.w + 2.0).ceil().min(f64::from(canvas_w));
                            let ry1 = (bbox.y + bbox.h + 2.0).ceil().min(f64::from(canvas_h));
                            let region = yanshi_core::Bbox::new(
                                rx0,
                                ry0,
                                (rx1 - rx0).max(0.0),
                                (ry1 - ry0).max(0.0),
                            );
                            let prior: std::collections::BTreeSet<yanshi_core::ObjectId> =
                                objects[..index].iter().map(|o| o.id.clone()).collect();
                            match assess_backdrop(
                                ctx,
                                &layer.id,
                                &prior,
                                region,
                                &support,
                                &below,
                                (canvas_w as usize, canvas_h as usize),
                            ) {
                                BackdropAssessment::Homogeneous(mean) => {
                                    shape_backdrop = Some(mean);
                                }
                                BackdropAssessment::Heterogeneous => {
                                    shape_raster_fallback = true;
                                    counts.flatten_heterogeneous_raster += 1;
                                    counts.note_reason("flatten_heterogeneous_backdrop");
                                }
                                BackdropAssessment::Unavailable => {
                                    counts.flatten_skipped += 1;
                                }
                            }
                        }
                    }
                    if shape_raster_fallback {
                        pending.push(index);
                        continue;
                    }
                    let (fill, emit_opacity) = if let Some(backdrop_lin) = shape_backdrop {
                        counts.shapes_flattened += 1;
                        let a = shape_alpha.clamp(0.0, 1.0) as f32;
                        let mixed = [
                            color[0] * a + backdrop_lin[0] * (1.0 - a),
                            color[1] * a + backdrop_lin[1] * (1.0 - a),
                            color[2] * a + backdrop_lin[2] * (1.0 - a),
                        ];
                        (svgx::srgb_hex(mixed), None)
                    } else {
                        (
                            svgx::srgb_hex([color[0], color[1], color[2]]),
                            Some(shape_alpha),
                        )
                    };
                    let mut attrs = if kind == yanshi_render::object::ShapeKind::Path && !has_fill {
                        " fill=\"none\"".to_string()
                    } else {
                        format!(" fill=\"{fill}\"")
                    };
                    if let Some(op) = emit_opacity {
                        if op < 0.9995 {
                            attrs.push_str(&format!(" fill-opacity=\"{}\"", svgx::fmt_num(op)));
                        }
                    }
                    if kind == yanshi_render::object::ShapeKind::Path
                        && has_fill
                        && fill_rule == yanshi_render::path::FillRule::EvenOdd
                    {
                        attrs.push_str(" fill-rule=\"evenodd\"");
                    }
                    if stroke_width > 0.0 {
                        if let Some(sc) = stroke_color {
                            attrs.push_str(&format!(
                                " stroke=\"{}\" stroke-width=\"{}\"",
                                svgx::srgb_hex([sc[0], sc[1], sc[2]]),
                                svgx::fmt_num(stroke_width)
                            ));
                            if sc[3] < 0.9995 {
                                attrs.push_str(&format!(
                                    " stroke-opacity=\"{}\"",
                                    svgx::fmt_num(f64::from(sc[3]))
                                ));
                                if flatten_active {
                                    counts.flatten_stroke_skipped += 1;
                                    flatten_stroke_warned = true;
                                }
                            }
                        }
                    }
                    let markup = match kind {
                        yanshi_render::object::ShapeKind::Rect => format!(
                            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{attrs}/>",
                            svgx::fmt_num(bbox.x),
                            svgx::fmt_num(bbox.y),
                            svgx::fmt_num(bbox.w),
                            svgx::fmt_num(bbox.h)
                        ),
                        yanshi_render::object::ShapeKind::Ellipse => format!(
                            "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"{attrs}/>",
                            svgx::fmt_num(bbox.x + bbox.w / 2.0),
                            svgx::fmt_num(bbox.y + bbox.h / 2.0),
                            svgx::fmt_num(bbox.w / 2.0),
                            svgx::fmt_num(bbox.h / 2.0)
                        ),
                        yanshi_render::object::ShapeKind::Polygon => {
                            let mut d = String::new();
                            for (i, (x, y)) in points.iter().enumerate() {
                                if i == 0 {
                                    d.push_str(&format!(
                                        "M {} {}",
                                        svgx::fmt_num(*x),
                                        svgx::fmt_num(*y)
                                    ));
                                } else {
                                    d.push_str(&format!(
                                        " L {} {}",
                                        svgx::fmt_num(*x),
                                        svgx::fmt_num(*y)
                                    ));
                                }
                            }
                            d.push_str(" z");
                            format!("<path d=\"{d}\"{attrs}/>")
                        }
                        yanshi_render::object::ShapeKind::Path => {
                            let mut d = String::new();
                            for sub in subpaths {
                                d.push_str(&format!(
                                    "M {} {}",
                                    svgx::fmt_num(sub.start.0),
                                    svgx::fmt_num(sub.start.1)
                                ));
                                for seg in &sub.segments {
                                    match seg {
                                        yanshi_render::path::PathSeg::Line { to } => {
                                            d.push_str(&format!(
                                                " L {} {}",
                                                svgx::fmt_num(to.0),
                                                svgx::fmt_num(to.1)
                                            ));
                                        }
                                        yanshi_render::path::PathSeg::Cubic { c1, c2, to } => {
                                            d.push_str(&format!(
                                                " C {} {} {} {} {} {}",
                                                svgx::fmt_num(c1.0),
                                                svgx::fmt_num(c1.1),
                                                svgx::fmt_num(c2.0),
                                                svgx::fmt_num(c2.1),
                                                svgx::fmt_num(to.0),
                                                svgx::fmt_num(to.1)
                                            ));
                                        }
                                    }
                                }
                                if sub.closed {
                                    d.push_str(" Z");
                                }
                            }
                            format!("<path d=\"{d}\"{attrs}/>")
                        }
                    };
                    nodes.push(SvgNode::Shape { markup });
                    counts.shapes_vector += 1;
                }
                Prim::Retouch {
                    kind,
                    points,
                    size,
                    hardness,
                    opacity,
                    ..
                } if kind == "erase" => {
                    let fringe = (size.max(1.0) / 2.0) * (1.0 - hardness.clamp(0.0, 1.0));
                    let hard = hardness >= 0.75 || fringe <= 2.0;
                    if hard && pending.is_empty() && !nodes.is_empty() {
                        match svgx::erase_mask_contours(&points, size, hardness, opacity, canvas) {
                            Some((contours, strength)) => {
                                mask_seq += 1;
                                let mask_id = format!("m{mask_seq}");
                                let d = svgx::contours_path_data(&contours);
                                let def = format!(
                                    "<mask id=\"{mask_id}\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{canvas_w}\" height=\"{canvas_h}\"><rect width=\"{canvas_w}\" height=\"{canvas_h}\" fill=\"#fff\"/><path d=\"{d}\" fill=\"#000\" fill-opacity=\"{}\"/></mask>",
                                    svgx::fmt_num(strength)
                                );
                                let children = std::mem::take(&mut nodes);
                                nodes.push(SvgNode::Masked {
                                    def,
                                    mask_id,
                                    children,
                                });
                                counts.erases_masked += 1;
                            }
                            None => {
                                collapse_through!(index);
                            }
                        }
                    } else if !nodes.is_empty() || !pending.is_empty() {
                        collapse_through!(index);
                    }
                }
                Prim::Adjustment { .. }
                | Prim::Filter { .. }
                | Prim::Liquify { .. }
                | Prim::Retouch { .. } => {
                    collapse_through!(index);
                }
                Prim::BakedBase { .. } => {
                    pending.push(index);
                }
                Prim::RasterPatch { .. } => match classify_text_provenance(&object.data) {
                    TextProvenanceState::Absent => {
                        pending.push(index);
                    }
                    TextProvenanceState::Broken(reason) => {
                        text_fallback!(object, index, reason);
                    }
                    TextProvenanceState::Usable(prov) => {
                        let Some((tx, ty)) = object.transform.translation() else {
                            text_fallback!(object, index, "text_transform_not_translation");
                            continue;
                        };
                        let Some(subset_blob) = prov.subset_blob.as_deref() else {
                            let reason = match prov.fallback_reason.as_deref() {
                                Some("font_license_unknown") => "font_license_unknown",
                                Some("subset_too_large") => "subset_too_large",
                                _ => "font_unavailable",
                            };
                            text_fallback!(object, index, reason);
                            continue;
                        };
                        let Some(family) = subset_family_name(subset_blob) else {
                            text_fallback!(object, index, "font_unavailable");
                            continue;
                        };
                        if !font_faces.contains_key(&family) {
                            let Ok(parsed) = subset_blob.parse::<yanshi_core::BlobHash>() else {
                                text_fallback!(object, index, "font_unavailable");
                                continue;
                            };
                            let Ok(subset_bytes) = ctx.workspace.store().get(&parsed) else {
                                text_fallback!(object, index, "font_unavailable");
                                continue;
                            };
                            font_faces.insert(
                                family.clone(),
                                font_face_def(&family, &crate::base64::encode(&subset_bytes)),
                            );
                        }
                        flush_pending!();
                        counts.texts_vector += 1;
                        nodes.push(SvgNode::Text {
                            x: prov.baseline_x + tx,
                            y: prov.baseline_y + ty,
                            font_size: prov.font_size_svg,
                            anchor: prov.anchor,
                            fill: format!(
                                "#{:02x}{:02x}{:02x}",
                                prov.color_rgba[0], prov.color_rgba[1], prov.color_rgba[2]
                            ),
                            fill_opacity: f64::from(prov.color_rgba[3]) / 255.0,
                            font_family: family,
                            font_name: prov.font,
                            subset_hash: subset_blob.to_owned(),
                            text: prov.text,
                        });
                    }
                },
                Prim::Text { .. } => {
                    counts.texts_builtin_raster += 1;
                    pending.push(index);
                }
                Prim::Unsupported { .. } => {
                    counts.objects_unsupported += 1;
                    pending.push(index);
                }
            }
        }
        flush_pending!();
        if flatten_active && backdrop_exact {
            if layer_blend_css.is_some() {
                backdrop_exact = false;
            } else {
                let keep_all: std::collections::BTreeSet<yanshi_core::ObjectId> =
                    objects.iter().map(|o| o.id.clone()).collect();
                match ctx.workspace.render_layer_objects_subset(
                    &ctx.doc_id,
                    full_region,
                    &layer.id,
                    &keep_all,
                ) {
                    Ok((w, h, rgba)) => composite_layer_into_below(
                        &mut below,
                        (canvas_w as usize, canvas_h as usize),
                        (0, 0),
                        w as usize,
                        h as usize,
                        &rgba,
                        layer.opacity as f32,
                    ),
                    Err(_) => backdrop_exact = false,
                }
            }
        }
        if !nodes.is_empty() {
            counts.layers_exported += 1;
            root_children.push(SvgNode::Group {
                opacity: layer.opacity,
                blend: layer_blend_css,
                children: nodes,
            });
        }
    }

    let mut defs: Vec<String> = Vec::new();
    let mut body = String::new();
    for node in &root_children {
        svg_write_node(node, &mut body, &mut defs);
    }
    defs.splice(0..0, font_faces.into_values());
    let mut svg = String::with_capacity(body.len() + 512);
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{canvas_w}\" height=\"{canvas_h}\" viewBox=\"0 0 {canvas_w} {canvas_h}\">"
    ));
    if !defs.is_empty() {
        svg.push_str("<defs>");
        for def in &defs {
            svg.push_str(def);
        }
        svg.push_str("</defs>");
    }
    svg.push_str(&body);
    svg.push_str("</svg>\n");
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("建输出目录失败：{} ⇒ {error}", parent.display())
                )
            })?;
        }
    }
    std::fs::write(&path, &svg).map_err(|error| {
        crate::tools::err_detail!(
            InvalidArgument,
            format!("写文件失败：{} ⇒ {error}", path.display())
        )
    })?;
    let render_warnings = ctx.workspace.last_render_warnings(&ctx.doc_id);
    let export_warnings = {
        let mut warnings = render_warnings.clone();
        if flatten_stroke_warned {
            warnings.push(format!(
                "有 {} 处**半透明描边**没能压平（`flatten_stroke_skipped`）⇒ 描边骑在形状边缘上 \
                 （一半压在 fill、一半压在背景）⇒ **压成单色必错一半** ⇒ 所以保留 `stroke-opacity`；\
                 代价是**描边**的颜色仍会在浏览器里按 sRGB 混合（与 PNG 可能有差异），\
                 而 **fill 已经逐通道一致** ✓",
                counts.flatten_stroke_skipped
            ));
        }
        warnings.extend(text_fallback_warnings);
        warnings
    };

    Ok(json!({
        "ok": true,
        "path": path.display().to_string(),
        "bytes": svg.len(),
        "sha256": yanshi_core::BlobHash::from_bytes(svg.as_bytes()).to_string(),
        "width": canvas_w,
        "height": canvas_h,
        "validated": validate,
        "layers_total": counts.layers_total,
        "layers_exported": counts.layers_exported,
        "layers_invisible_skipped": counts.layers_invisible,
        "layers_rasterized": counts.layers_rasterized,
        "layers_collapsed": counts.layers_collapsed,
        "strokes_vector": counts.strokes_vector,
        "strokes_vector_native": counts.strokes_vector_native,
        "strokes_double_layered": counts.strokes_double_layered,
        "strokes_raster": counts.strokes_raster,
        "strokes_empty": counts.strokes_empty,
        "raster_reasons": counts.raster_reasons,
        "shapes_vector": counts.shapes_vector,
        "flatten_requested": flatten_requested,
        "flatten_active": flatten_active,
        "strokes_flattened": counts.strokes_flattened,
        "shapes_flattened": counts.shapes_flattened,
        "flatten_heterogeneous_raster": counts.flatten_heterogeneous_raster,
        "flatten_skipped": counts.flatten_skipped,
        "flatten_stroke_skipped": counts.flatten_stroke_skipped,
        "images_embedded": counts.images_embedded,
        "texts_vector": counts.texts_vector,
        "texts_raster_fallback": counts.texts_raster_fallback,
        "texts_builtin_raster": counts.texts_builtin_raster,
        "erases_masked": counts.erases_masked,
        "objects_unsupported": counts.objects_unsupported,
        "instances_unresolved": counts.instances_unresolved,
        "validate_failed": counts.validate_failed,
        "warnings": export_warnings,
    }))
}
