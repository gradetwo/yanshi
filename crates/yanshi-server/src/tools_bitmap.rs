//! **位图工具**（`put_blob` / `import_image`）。

use super::*;

#[cfg(feature = "raw")]
fn merge_raw_detection(value: &mut Value, declared_mime: &str, bytes: &[u8]) {
    let Some(probe) = yanshi_render::probe_raw_source(bytes) else {
        return;
    };
    value["mime_type"] = json!(yanshi_render::RAW_SOURCE_MIME);
    value["detected"] = json!({
        "format": "raw",
        "source_format": probe.source_format,
        "make": probe.make,
        "model": probe.model,
    });
    if declared_mime != yanshi_render::RAW_SOURCE_MIME {
        value["declared_mime_type"] = json!(declared_mime);
    }
}

#[cfg(not(feature = "raw"))]
fn merge_raw_detection(_value: &mut Value, _declared_mime: &str, _bytes: &[u8]) {}

pub(super) fn write_put_blob(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let cap = crate::file_source::max_upload_bytes();
    let path_arg = optional_str(args, "path");
    let has_b64 = args.get("data_base64").and_then(Value::as_str).is_some();
    if path_arg.is_some() && has_b64 {
        crate::file_source::check_exclusive(&["path", "data_base64"])?;
    }
    if let Some(bytes) = crate::file_source::decode_base64_param(args, "data_base64", cap)? {
        let hash = ctx.workspace.put_blob(&bytes)?;
        let declared = optional_str(args, "mime_type").unwrap_or_else(|| "image/png".to_owned());
        let mut value = json!({
            "ok": true,
            "blob_hash": hash.to_string(),
            "size": bytes.len(),
            "mime_type": declared,
            "source": "base64",
        });
        merge_raw_detection(&mut value, &declared, &bytes);
        return Ok(value);
    }
    let path = match path_arg {
        Some(path) => path,
        None => require_str(args, "path")?,
    };
    if crate::file_source::is_http_url(&path) {
        let fetched = match ctx.take_prefetched_url(&path) {
            Some(fetched) => fetched,
            None => crate::file_source::fetch_url(&path)?,
        };
        let hash = ctx.workspace.put_blob(&fetched.bytes)?;
        let declared = optional_str(args, "mime_type").unwrap_or_else(|| "image/png".to_owned());
        let mut value = json!({
            "ok": true,
            "blob_hash": hash.to_string(),
            "size": fetched.bytes.len(),
            "mime_type": declared,
            "source": "url",
            "source_url": path,
            "final_url": fetched.final_url,
        });
        if let Some(content_type) = &fetched.content_type {
            value["content_type"] = json!(content_type);
        }
        if let Some(detected) = fetched.detected_format {
            value["detected_format"] = json!(detected);
        }
        if fetched.content_type_mismatch {
            value["content_type_mismatch"] = json!(true);
        }
        merge_raw_detection(&mut value, &declared, &fetched.bytes);
        return Ok(value);
    }
    if let Some(scheme) = crate::file_source::url_scheme(&path) {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!(
                "path 的 scheme 不支持：{scheme}://（只接受 http:// 与 https://；本地文件请直接给路径，不要用 file://）"
            )),
        ));
    }
    let (bytes, _resolved) =
        crate::file_source::resolve_local_path(&path, ctx.workspace.root_path(), cap)?;
    let hash = ctx.workspace.put_blob(&bytes)?;
    let declared = optional_str(args, "mime_type").unwrap_or_else(|| "image/png".to_owned());
    let mut value = json!({
        "ok": true,
        "blob_hash": hash.to_string(),
        "size": bytes.len(),
        "mime_type": declared,
    });
    merge_raw_detection(&mut value, &declared, &bytes);
    Ok(value)
}

#[cfg(feature = "raw")]
fn push_response_warning(object: &mut serde_json::Map<String, Value>, warning: String) {
    let mut warnings = object
        .get("warnings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    warnings.push(Value::String(warning));
    object.insert("warnings".to_owned(), Value::Array(warnings));
}

pub(super) fn write_import_image(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    // V9.0 A6：支持直接传本地图片 `path`（自动入库 blob、解析宽高并补全缺省 region），一键导入参考字帖/底图
    let (bitmap, auto_dims): (Value, Option<(u32, u32)>) = if args.get("bitmap").is_none() {
        if let Some(img_path) = optional_str(args, "path") {
            let export_dir = export_root_for(ctx.workspace.root_path());
            let (bytes, _) = crate::file_source::resolve_local_image_path(
                &img_path,
                ctx.workspace.root_path(),
                &export_dir,
                crate::file_source::max_upload_bytes(),
            )?;
            let (iw, ih, mime) = if let Some((w, h, _)) = yanshi_render::png::decode_png(&bytes) {
                (w, h, "image/png")
            } else if let Some((w, h, _)) = yanshi_render::decode_jpeg(&bytes) {
                (w, h, "image/jpeg")
            } else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    format!("解码图片 `{img_path}` 失败（仅支持 PNG / JPEG）")
                ));
            };
            let hash = ctx.workspace.put_blob(&bytes)?;
            (
                json!({
                    "blob_hash": hash.to_string(),
                    "size": bytes.len(),
                    "mime_type": mime,
                    "width": iw,
                    "height": ih,
                }),
                Some((iw, ih)),
            )
        } else {
            (require_object(args, "bitmap")?.clone(), None)
        }
    } else {
        (require_object(args, "bitmap")?.clone(), None)
    };
    const BITMAP_KEYS: [&str; 5] = ["blob_hash", "size", "mime_type", "width", "height"];
    if let Some(obj) = bitmap.as_object() {
        for key in obj.keys() {
            if !BITMAP_KEYS.contains(&key.as_str()) {
                crate::tools::bail_invalid!("bitmap 含未知键 `{key}`（只认 blob_hash/size/mime_type/width/height）⇒ 未知参数不会被静默忽略，请去掉它或先用 put_blob 入库" );
            }
        }
    }
    if bitmap
        .get("blob_hash")
        .and_then(Value::as_str)
        .is_none_or(|hash| hash.is_empty())
    {
        return Err(crate::tools::err_detail!(InvalidArgument, "bitmap 缺 blob_hash（或为空）⇒ 导入的位图没有可解码的 blob，请先用 put_blob 把文件入库，再把返回的 blob_hash 填进 bitmap" .to_owned()));
    }
    let region = if let Some(reg_val) = args.get("region") {
        parse_bbox(reg_val)?
    } else if let Some((iw, ih)) = auto_dims {
        let rw = args
            .get("width")
            .and_then(Value::as_f64)
            .unwrap_or(f64::from(iw));
        let rh = args
            .get("height")
            .and_then(Value::as_f64)
            .unwrap_or(f64::from(ih));
        let rx = args.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let ry = args.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        yanshi_core::Bbox {
            x: rx,
            y: ry,
            w: rw.max(1.0),
            h: rh.max(1.0),
        }
    } else {
        parse_bbox(require_object(args, "region")?)?
    };
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let mut blob_refs: Vec<Value> = vec![json!(bitmap
        .get("blob_hash")
        .and_then(Value::as_str)
        .unwrap_or_default())];
    if let Some(subset) = args
        .get("text_provenance")
        .and_then(|prov| prov.get("subset_blob"))
        .and_then(Value::as_str)
    {
        blob_refs.push(json!(subset));
    }
    let mut payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "type": "raster_patch",
        "bitmap": bitmap,
        "refs": {"blobs": blob_refs},
        "region": {"x": region.x, "y": region.y, "w": region.w, "h": region.h},
        "width": region.w as u64,
        "height": region.h as u64,
    });
    if let Some(medium) = args.get("medium") {
        if !medium.is_null() {
            payload["medium"] = medium.clone();
        }
    }
    if let Some(provenance) = args.get("text_provenance") {
        if !provenance.is_null() {
            payload["text_provenance"] = provenance.clone();
        }
    }
    if let Some(source) = args.get("source") {
        if !source.is_null() {
            payload["source"] = source.clone();
        }
    }
    if let Some(gid) = args.get("group_id").and_then(Value::as_str) {
        payload["group_id"] = json!(gid);
    }
    if let Some(lbl) = args.get("label").and_then(Value::as_str) {
        payload["label"] = json!(lbl);
    }
    if let Some(blend) = args.get("blend") {
        if !blend.is_null() {
            payload["blend"] = blend.clone();
        }
    }
    #[cfg(feature = "raw")]
    let mut raw_import: Option<RawImportOutcome> = None;
    #[cfg(feature = "raw")]
    {
        let declared_mime = bitmap
            .get("mime_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if yanshi_render::is_raw_source_mime(declared_mime) {
            let outcome = build_raw_import_plan(ctx, &bitmap, args.get("raw_options"))?;
            payload["raw_develop"] = outcome.record_json.clone();
            payload["raw_meta"] = outcome.meta_json.clone();
            raw_import = Some(outcome);
        } else if let Some(options) = args.get("raw_options") {
            if !options.is_null() {
                crate::tools::bail_invalid!("raw_options 只能用于 RAW 源对象（bitmap.mime_type = {}），本对象的 mime_type 是 {declared_mime}——展开参数不会被静默忽略，请去掉 raw_options 或先把 RAW 文件经 put_blob 入库", yanshi_render::RAW_SOURCE_MIME );
            }
        }
    }

    #[cfg(feature = "raw")]
    let skip_tiles = raw_import.is_some();
    #[cfg(not(feature = "raw"))]
    {
        if let Some(options) = args.get("raw_options") {
            if !options.is_null() {
                crate::tools::bail_invalid!(
                    "当前构建未启用 raw feature，无法使用 raw_options（请使用 --features raw 重新编译，或去掉 raw_options）"
                );
            }
        }
    }
    #[cfg(not(feature = "raw"))]
    let skip_tiles = false;
    if region.w.max(region.h) >= 64.0 && !skip_tiles {
        let blob_hash = bitmap
            .get("blob_hash")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mime = bitmap
            .get("mime_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(index_hash) =
            build_bitmap_tile_index(ctx, blob_hash, mime, region.w as u32, region.h as u32)
        {
            payload["tiles"] = json!(index_hash);
        }
    }

    let hash_for_check = payload
        .get("bitmap")
        .and_then(|b| b.get("blob_hash"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mime_for_check = payload
        .get("bitmap")
        .and_then(|b| b.get("mime_type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let format_supported = yanshi_render::raster_mime_supported(&mime_for_check);
    let decodable = ctx.workspace.blob_decodable(&hash_for_check) && format_supported;
    let result = ctx.commit(AtomKind::ImportImage, payload)?;
    let bbox = region_of(&result).or(Some(region));
    let mut out = finish_mutation(ctx, &result, bbox)?;
    if let Some(object) = out.as_object_mut() {
        object.insert("blob_decodable".to_owned(), json!(decodable));
        if !decodable && !format_supported {
            object.insert(
                "note".to_owned(),
                json!(format!(
                    "格式 {mime_for_check} 内核解不开 ⇒ 这一块不会画出来（内核仅支持 raw/PNG/JPEG，请先转码）"
                )),
            );
        } else if !decodable {
            object.insert(
                "note".to_owned(),
                json!(format!(
                    "blob {hash_for_check} 解不开 ⇒ 这一块不会画出来（手写文件要包 RenderCodec 头 [0x00][TAG]，或用 put_blob）"
                )),
            );
        }
    }
    #[cfg(feature = "raw")]
    if let Some(outcome) = raw_import {
        if let Some(object) = out.as_object_mut() {
            object.insert("raw_meta".to_owned(), outcome.meta_json.clone());
            object.insert("raw_develop".to_owned(), outcome.record_json.clone());
            if !outcome.warnings.is_empty() {
                object.insert("warnings".to_owned(), json!(outcome.warnings));
            }
            let declared_w = region.w.max(0.0);
            let declared_h = region.h.max(0.0);
            let developed_w = outcome.developed_width as f64;
            let developed_h = outcome.developed_height as f64;
            object.insert(
                "declared_region".to_owned(),
                json!({"x": region.x, "y": region.y, "w": region.w, "h": region.h}),
            );
            object.insert(
                "developed_dimensions".to_owned(),
                json!({"width": outcome.developed_width, "height": outcome.developed_height}),
            );
            object.insert(
                "cropped_px".to_owned(),
                json!({"w": (developed_w - declared_w).max(0.0), "h": (developed_h - declared_h).max(0.0)}),
            );
            let padded_w = (declared_w - developed_w).max(0.0);
            let padded_h = (declared_h - developed_h).max(0.0);
            object.insert(
                "padded_px".to_owned(),
                json!({"w": padded_w, "h": padded_h}),
            );
            if padded_w > 0.0 || padded_h > 0.0 {
                push_response_warning(
                    object,
                    format!(
                        "白边提示：声明 region 比展开图大，留白 {padded_w}×{padded_h}px 透明、导出压平时呈白边（见 padded_px）"
                    ),
                );
            }
            if let Some(lens_match) = outcome
                .record_json
                .get("lens_match")
                .and_then(Value::as_str)
            {
                object.insert("lens_match".to_owned(), json!(lens_match));
                let applied = outcome
                    .record_json
                    .get("applied_lens_profile")
                    .is_some_and(|profile| !profile.is_null());
                object.insert("lens_correction_applied".to_owned(), json!(applied));
            }
        }
        let adjustment = spawn_default_exposure_adjustment(ctx, &layer_id)?;
        if let Some(object) = out.as_object_mut() {
            object.insert("default_adjustment".to_owned(), adjustment);
            let tone = outcome
                .record_json
                .get("tone")
                .and_then(Value::as_str)
                .unwrap_or("standard");
            push_response_warning(
                object,
                format!("已按 RAW 缺省曝光 +{DEFAULT_RAW_EXPOSURE_EV}EV 烘焙（基调 {tone}）"),
            );
        }
        if outcome.wb_auto {
            match estimate_import_white_balance(ctx, &layer_id, &object_id) {
                Ok(super::tools_auto::WbOutcome::Applied(
                    temperature,
                    tint,
                    confidence,
                    rationale,
                )) => {
                    if temperature == 0.0 && tint == 0.0 {
                        if let Some(object) = out.as_object_mut() {
                            push_response_warning(
                                object,
                                "wb=auto：估计为 (0, 0)，已无残余偏色，不落缺省白平衡对象"
                                    .to_owned(),
                            );
                        }
                    } else {
                        let adjustment = spawn_default_white_balance_adjustment(
                            ctx,
                            &layer_id,
                            temperature,
                            tint,
                        )?;
                        if let Some(object) = out.as_object_mut() {
                            let mut echo = adjustment.as_object().cloned().unwrap_or_default();
                            echo.insert("confidence".to_owned(), json!(confidence.as_str()));
                            echo.insert("rationale".to_owned(), json!(rationale));
                            object.insert("default_white_balance".to_owned(), Value::Object(echo));
                            push_response_warning(
                                object,
                                format!(
                                    "wb=auto：已按 C1 估计落成缺省白平衡 (T, Ti)=({temperature:.3}, {tint:.3})，置信 {}（锚点数/召回率/散布见 default_white_balance.rationale）",
                                    confidence.as_str()
                                ),
                            );
                        }
                    }
                }
                Ok(super::tools_auto::WbOutcome::Skipped(reason)) => {
                    if let Some(object) = out.as_object_mut() {
                        push_response_warning(
                            object,
                            format!("wb=auto：估计跳过（{reason}），白平衡保持 as-shot"),
                        );
                    }
                }
                Err(error) => {
                    if let Some(object) = out.as_object_mut() {
                        push_response_warning(
                            object,
                            format!("wb=auto：估计失败（{error}），白平衡保持 as-shot"),
                        );
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(feature = "raw")]
struct RawImportOutcome {
    record_json: Value,
    meta_json: Value,
    warnings: Vec<String>,
    /// 方向换算后（+ 预览档降采样后）的展开尺寸（B3 回显用，与 `develop()`
    developed_width: u32,
    developed_height: u32,
    /// 请求的 WB 模式是否为 auto（Y-05）：`plan.record.wb` 的原样转述，
    wb_auto: bool,
}

#[cfg(feature = "raw")]
fn build_raw_import_plan(
    ctx: &ToolContext<'_>,
    bitmap: &Value,
    raw_options: Option<&Value>,
) -> Result<RawImportOutcome> {
    let hash = bitmap
        .get("blob_hash")
        .and_then(Value::as_str)
        .unwrap_or("");
    let parsed: yanshi_core::BlobHash = hash.parse().map_err(|_| {
        crate::tools::err_detail!(
            InvalidArgument,
            format!("RAW 源 bitmap.blob_hash 非法：{hash}")
        )
    })?;
    let bytes = ctx.workspace.store().get(&parsed).map_err(|error| {
        crate::tools::err_detail!(
            InvalidArgument,
            format!("RAW 源 blob 取不到（{hash}）：{error}")
        )
    })?;
    let decoded = yanshi_raw::decode_bytes(&bytes).map_err(|error| {
        crate::tools::err_detail!(InvalidArgument, format!("RAW 源解码失败：{error}"))
    })?;
    let mut plan = yanshi_raw::plan_import(&decoded, raw_options)
        .map_err(|error| crate::tools::err_detail!(InvalidArgument, error.to_string()))?;
    plan.record.source_blob = Some(hash.to_owned());
    let record_json = serde_json::to_value(&plan.record).map_err(|error| {
        crate::tools::err_detail!(
            PreconditionFailed,
            format!("raw_develop 记录序列化失败：{error}")
        )
    })?;
    let meta_json = serde_json::to_value(&plan.meta).map_err(|error| {
        crate::tools::err_detail!(PreconditionFailed, format!("raw_meta 序列化失败：{error}"))
    })?;
    let (developed_width, developed_height) = yanshi_raw::develop::developed_dimensions(
        plan.meta.width,
        plan.meta.height,
        plan.meta.orientation,
        plan.record.developed_max_edge,
    );
    Ok(RawImportOutcome {
        record_json,
        meta_json,
        warnings: plan.warnings,
        developed_width,
        developed_height,
        wb_auto: plan.record.wb == yanshi_raw::WbMode::Auto,
    })
}

pub(super) const DEFAULT_RAW_EXPOSURE_EV: f64 = 0.5;

pub(super) const RAW_DEFAULT_EXPOSURE_NAME: &str = "RAW 缺省曝光（自动生成，可改可删）";

pub(super) const RAW_DEFAULT_WB_NAME: &str = "RAW 缺省白平衡（自动生成，可改可删）";

#[cfg(feature = "raw")]
fn spawn_default_exposure_adjustment(ctx: &mut ToolContext<'_>, layer_id: &str) -> Result<Value> {
    let adjustment_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let args = json!({
        "layer_id": layer_id,
        "object_id": adjustment_id,
        "adjustment_type": "exposure",
        "params": {"ev": DEFAULT_RAW_EXPOSURE_EV},
        "name": RAW_DEFAULT_EXPOSURE_NAME,
    });
    write_add_effect(ctx, &args, EffectKind::Adjustment)?;
    Ok(json!({
        "object_id": adjustment_id,
        "adjustment_type": "exposure",
        "params": {"ev": DEFAULT_RAW_EXPOSURE_EV},
    }))
}

#[cfg(feature = "raw")]
fn estimate_import_white_balance(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    object_id: &str,
) -> std::result::Result<super::tools_auto::WbOutcome, String> {
    let state = document_state(ctx).map_err(|error| format!("读文档状态失败：{error:?}"))?;
    let (doc_width, doc_height) = (state.width, state.height);
    drop(state);
    let mut keep = std::collections::BTreeSet::new();
    keep.insert(object_id.to_owned());
    let bbox = Bbox::new(0.0, 0.0, doc_width as f64, doc_height as f64);
    let (src_width, src_height, full_pixels) = ctx
        .workspace
        .render_layer_objects_subset(&ctx.doc_id, bbox, layer_id, &keep)
        .map_err(|error| format!("源对象渲染失败：{error:?}"))?;
    if src_width == 0 || src_height == 0 || full_pixels.is_empty() {
        return Err("源对象渲染尺寸为零".to_owned());
    }
    let (proxy_pixels, proxy_width, proxy_height) = super::presets::box_downsample(
        &full_pixels,
        src_width,
        src_height,
        super::tools_auto::PROXY_MAX_EDGE,
    );
    let stats = yanshi_render::stats::image_stats_rgba8(&proxy_pixels, proxy_width, proxy_height);
    if stats.count == 0 {
        return Err("代理图无不透明像素".to_owned());
    }
    let scene = super::tools_auto::classify_scene(&stats);
    Ok(super::tools_auto::estimate_wb(&stats, &scene))
}

#[cfg(feature = "raw")]
fn spawn_default_white_balance_adjustment(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    temperature: f32,
    tint: f32,
) -> Result<Value> {
    let adjustment_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let args = json!({
        "layer_id": layer_id,
        "object_id": adjustment_id,
        "adjustment_type": "white_balance",
        "params": {"temperature": temperature, "tint": tint},
        "name": RAW_DEFAULT_WB_NAME,
        "raw_default_wb": {"temperature": temperature, "tint": tint},
    });
    write_add_effect(ctx, &args, EffectKind::Adjustment)?;
    Ok(json!({
        "object_id": adjustment_id,
        "adjustment_type": "white_balance",
        "params": {"temperature": temperature, "tint": tint},
    }))
}
