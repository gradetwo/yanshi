//! 笔刷预览、色卡试笔、资产导入与纹理列表工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_brush_preview(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let preview_explicit_max_px = explicit_max_px(args)?;
    let preview_wants_image = wants_return_image(args);
    let preview_max_px = preview_explicit_max_px.or_else(|| {
        if optional_bool(args, "return_image").unwrap_or(false) {
            Some(RETURN_IMAGE_DEFAULT_MAX_PX)
        } else {
            None
        }
    });
    let brush_name = require_str(args, "brush")?;
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    if size <= 0.0 {
        return Err(err_detail!(InvalidArgument, "size 必须大于 0"));
    }
    if size > 512.0 {
        bail_invalid!("预览的 size 上限是 512 ✓（要给的是 {size}）—— 预览是「看这支笔长什么样」✓，出图请用 brush_stroke + export_png ✓");
    }
    let points = match args.get("points") {
        Some(value) if !value.is_null() => parse_brush_points(args)?,
        _ => default_preview_points(size),
    };
    let points = if optional_bool(args, "smooth").unwrap_or(false) {
        smooth_stroke_points(&points)
    } else {
        points
    };
    let mut points = points;
    let mut preview_tilts = parse_brush_point_tilts(args, BrushSensors::default())?;
    if let Some(cal) = optional_str(args, "calligraphy") {
        apply_calligraphy_dynamics(&mut points, &mut preview_tilts, &cal)?;
        apply_curvature_turn_dynamics(&mut points);
    }
    let ink_tone_res = match optional_str(args, "ink_tone") {
        Some(t) => Some(resolve_ink_tone_preset(&t)?),
        None => None,
    };
    let norm_color = args
        .get("color")
        .filter(|v| !v.is_null())
        .map(normalize_chinese_color_value);
    let norm_color_to = args
        .get("color_to")
        .filter(|v| !v.is_null())
        .map(|v| normalize_chinese_color_value(v).0);
    let eff_color = norm_color
        .as_ref()
        .map(|(v, _)| v)
        .or_else(|| ink_tone_res.as_ref().map(|(c, _, _)| c));
    let eff_opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .or_else(|| ink_tone_res.as_ref().map(|(_, op, _)| *op));
    let mut paint = paint_brush(
        ctx,
        &brush_name,
        &points,
        Some(size),
        eff_color,
        norm_color_to.as_ref().or_else(|| args.get("color_to")),
        eff_opacity,
        args.get("hardness").and_then(Value::as_f64),
        optional_bool(args, "read_canvas").unwrap_or(false),
        None,
        args.get("brush_params"),
        yanshi_render::color::ColorMixing::Rgb,
        &[],
        preview_background(args),
        BrushSensors::default(),
        parse_color_space_arg(args)?,
    )?;
    let ink_load_cfg = parse_ink_load_config(args, parse_color_space_arg(args)?)?;
    let preview_dep = ink_tone_res.as_ref().map(|(_, _, d)| *d).unwrap_or(0.0);
    let long_dry = ink_load_cfg
        .as_ref()
        .map(|c| c.longitudinal_dry_shift)
        .unwrap_or(0.0);
    let bristle_cfg = parse_bristle_split_config(args, &brush_name, preview_dep, long_dry)?;
    if ink_load_cfg.is_some() || bristle_cfg.is_some() || preview_tilts.is_some() {
        apply_chinese_ink_fused_rgba(
            &mut paint.rgba,
            paint.x0,
            paint.y0,
            paint.width,
            paint.height,
            &points,
            preview_tilts.as_deref(),
            None,
            BrushSensors::default(),
            (size * 0.5).max(2.0),
            preview_dep.max(long_dry * 0.8),
            ink_load_cfg.as_ref(),
            bristle_cfg.as_ref(),
            DabProfile::Round,
            0,
        );
    }
    let ink_type_opt = optional_str(args, "ink_type");
    let pig_gran = norm_color
        .as_ref()
        .and_then(|(_, p)| p.map(|x| x.granulation))
        .unwrap_or(0.0);
    if ink_type_opt.is_some() || pig_gran >= 0.12 {
        apply_ink_granulation_rgba(
            &mut paint.rgba,
            paint.x0,
            paint.y0,
            paint.width,
            paint.height,
            ink_type_opt.as_deref(),
            pig_gran,
            0,
        )?;
    }
    let (width, height) = (paint.width as u32, paint.height as u32);
    let png = yanshi_render::png::encode_png(width, height, &paint.rgba).ok_or_else(|| {
        err_detail!(
            ResourceExhausted,
            format!("预览尺寸 {width}×{height} 超出 PNG 编码能力")
        )
    })?;
    let bytes = png.len();
    let hash = ctx.workspace.store().put(&png)?.to_string();
    let ink_footprint = paint.rgba.chunks_exact(4).filter(|px| px[3] != 0).count();
    let delta_regime = if paint.fed_base {
        "canvas_base"
    } else {
        "document_background_base"
    };
    let mut value = json!({
        "ok": true,
        "brush": paint.name,
        "width": width,
        "height": height,
        "painted_pixels": paint.painted,
        "ink_footprint_pixels": ink_footprint,
        "ink_pixels": ink_footprint,
        "delta_regime": delta_regime,
        "max_channel_delta": paint.max_delta,
        "delta_median": paint.delta_distribution.median,
        "delta_p90": paint.delta_distribution.p90,
        "delta_p99": paint.delta_distribution.p99,
        "changed_pixels": paint.delta_distribution.changed_pixels,
        "steps": paint.steps,
        "blob_hash": hash,
        "thumb_url": format!("yanshi://blob/{hash}"),
        "mime_type": "image/png",
        "bytes": bytes,
    });
    if optional_bool(args, "read_canvas").unwrap_or(false) {
        value["read_canvas"] = json!(true);
        value["read_canvas_effective"] = json!(false);
        if args.get("background").is_some_and(|v| !v.is_null()) {
            value["background_applied"] = json!(false);
            value["background_note"] = json!("`background` 被 `read_canvas` 覆盖：读画布会用文档的可见像素，
所以传进来的纯色底不会出现在预览里（两个参数互斥，`read_canvas` 优先）。要纯色底就别传 `read_canvas`。");
        }
        value["read_canvas_note"] =
            json!("read_canvas 只改变了笔刷是否走『读画布』那条路（会读画布的笔因此输出不同）；**底图内容仍未读入** ⇒ 预览里的底**仍是**空白**（渲染层未提交，见 brush-capability-gap 第一百七十八节）。所以『读数与画上去一致』**仍未达成**。");
    }
    value["target_layer_supported"] = json!(false);
    value["target_layer_note"] = json!("预览不支持只读某一层（没有 layer_id 参数）：`render_region_raw` 读的是文档合成。要做这种预览，需要渲染层提供按层读取；这与「底图内容仍未读入」是同一处限制。要只看一层，用 export_png 的 layer_id（它走文档合成，能按层导出）。");
    if let Some(hint) = paint.short_stroke_hint {
        value["warnings"] = json!([hint]);
    }
    value["color_space"] = json!("srgb");
    value["color_space_note"] = json!("`brush_preview` 恒在 **sRGB 字节空间**混色（`ColorMixing::Rgb` 直接对 u8 插值；`Pigment` 也以 `ks_to_srgb` 结束）⇒ **不是 linear**。所以 `max_channel_delta` 这类差值也在 sRGB 里量；若你的参考图或计算在 linear/LAB/HSV 里，**Δ 不能直接比**。输入色的解释空间另见 `applied.color_space`（`color_space` 参数：`srgb`/`linear`，不传 ⇒ 量级切换；只改输入解释，不改混色与输出）。");
    value["applied"] = applied_echo(ctx, args);
    if let Some(raw_path) = optional_str(args, "output_path") {
        let target = guarded_output_path(ctx, &raw_path)?;
        let overwritten = target.exists();
        std::fs::write(&target, &png).map_err(|error| {
            err_detail!(
                InvalidArgument,
                format!("写文件失败：{} ⇒ {error}", target.display())
            )
        })?;
        value["image_file"] = json!({
            "path": target.display().to_string(),
            "bytes": bytes,
            "width": width,
            "height": height,
            "mime_type": "image/png",
            "overwritten": overwritten,
        });
    } else if preview_wants_image {
        match preview_max_px {
            Some(cap) => match encode_image_capped(&paint.rgba, width, height, cap) {
                Some((capped, capped_w, capped_h, scaled)) => {
                    value["image"] = json!({
                        "mime_type": "image/png",
                        "data": base64::encode(&capped),
                        "width": capped_w,
                        "height": capped_h,
                    });
                    if scaled {
                        value["scaled_from"] = json!([width, height]);
                        value["scaled_note"] = json!(format!(
                            "预览 {}×{} 超过 max_px={}，已自动缩小到 {}×{} 内嵌；要看原尺寸请传 max_px={}",
                            width,
                            height,
                            cap,
                            capped_w,
                            capped_h,
                            width.max(height)
                        ));
                    }
                }
                None => {
                    value["image_omitted"] = json!(true);
                    value["image_omitted_reason"] = json!("预览图缩放或编码失败，未内嵌 base64");
                }
            },
            None => {
                value["image"] = json!({
                    "mime_type": "image/png",
                    "data": base64::encode(&png),
                    "width": width,
                    "height": height,
                });
            }
        }
    }
    Ok(value)
}

pub(super) fn write_swatch_brush_strokes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let swatch_explicit_max_px = explicit_max_px(args)?;
    let swatch_max_px = swatch_explicit_max_px.or_else(|| {
        if optional_bool(args, "return_image").unwrap_or(false) {
            Some(RETURN_IMAGE_DEFAULT_MAX_PX)
        } else {
            None
        }
    });
    let names = |key: &str| -> Vec<Value> {
        match args.get(key) {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::String(one)) => vec![Value::String(one.clone())],
            _ => Vec::new(),
        }
    };
    let brushes = names("brushes");
    let colors = names("colors");
    if brushes.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            "brushes 不能为空（给一个字符串数组，如 [\"Blender\",\"blending\"]）"
        ));
    }
    let colors = if colors.is_empty() {
        vec![Value::Null]
    } else {
        colors
    };
    let mut paths: Vec<Option<Value>> = match args.get("paths") {
        Some(Value::Array(items)) if !items.is_empty() => items.iter().cloned().map(Some).collect(),
        _ => vec![None],
    };
    if paths.is_empty() {
        paths = vec![None];
    }
    let area_preview = matches!(
        args.get("preview_size")
            .and_then(Value::as_str)
            .unwrap_or("single"),
        "area" | "patch" | "large"
    );
    let output_dir = match optional_str(args, "output_path") {
        Some(raw) => {
            let dir = guarded_output_path(ctx, &raw)?;
            std::fs::create_dir_all(&dir).map_err(|error| {
                err_detail!(
                    PreconditionFailed,
                    format!("建不了输出目录 {}：{error}", dir.display())
                )
            })?;
            Some(dir)
        }
        None => None,
    };
    let mut swatches: Vec<Value> = Vec::new();
    for brush in &brushes {
        for color in &colors {
            for (path_index, path) in paths.iter().enumerate() {
                let mut sub = serde_json::Map::new();
                sub.insert("brush".to_owned(), brush.clone());
                if let Some(size) = args.get("size") {
                    sub.insert("size".to_owned(), size.clone());
                }
                if !color.is_null() {
                    sub.insert("color".to_owned(), color.clone());
                }
                if let Some(points) = path {
                    sub.insert("points".to_owned(), points.clone());
                } else if area_preview {
                    let preview_size = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
                    sub.insert(
                        "points".to_owned(),
                        json!(area_preview_points(preview_size)
                            .into_iter()
                            .map(|(x, y, pressure)| json!([x, y, pressure]))
                            .collect::<Vec<_>>()),
                    );
                }
                if let Some(smooth) = args.get("smooth") {
                    sub.insert("smooth".to_owned(), smooth.clone());
                }
                if let Some(params) = args.get("brush_params") {
                    sub.insert("brush_params".to_owned(), params.clone());
                }
                for key in [
                    "background",
                    "read_canvas",
                    "opacity",
                    "hardness",
                    "color_to",
                    "ink_tone",
                    "ink_load",
                    "wet_ink",
                    "paper_type",
                    "bristle_split",
                    "calligraphy",
                    "ink_type",
                ] {
                    if let Some(value) = args.get(key) {
                        sub.insert(key.to_owned(), value.clone());
                    }
                }
                let wants_image = wants_return_image(args);
                let wants_file = output_dir.is_some();
                let image_allowed = (wants_image || wants_file) && swatches.len() < 8;
                if image_allowed {
                    if let Some(dir) = &output_dir {
                        let file = dir.join(format!("swatch_{}.png", swatches.len()));
                        sub.insert(
                            "output_path".to_owned(),
                            Value::String(file.display().to_string()),
                        );
                    } else {
                        sub.insert("include_image".to_owned(), Value::Bool(true));
                        if let Some(cap) = swatch_max_px {
                            sub.insert("max_px".to_owned(), json!(cap));
                        }
                    }
                }
                match write_brush_preview(ctx, &Value::Object(sub)) {
                    Ok(rendered) => swatches.push(json!({
                        "brush": brush,
                        "color": color,
                        "path_index": path_index,
                        "ok": true,
                        "painted_pixels": rendered.get("painted_pixels").cloned().unwrap_or(Value::Null),
                        "ink_footprint_pixels": rendered
                            .get("ink_footprint_pixels")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "ink_pixels": rendered.get("ink_pixels").cloned().unwrap_or(Value::Null),
                        "delta_regime": rendered.get("delta_regime").cloned().unwrap_or(Value::Null),
                        "max_channel_delta": rendered
                            .get("max_channel_delta")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "thumb_url": rendered.get("thumb_url").cloned().unwrap_or(Value::Null),
                        "mime_type": rendered.get("mime_type").cloned().unwrap_or(Value::Null),
                        "image": rendered.get("image").cloned().unwrap_or(Value::Null),
                        "image_file": rendered.get("image_file").cloned().unwrap_or(Value::Null),
                        "image_skipped": if (wants_image || wants_file) && !image_allowed {
                            json!("超过 8 张上限，用 thumb_url 取图")
                        } else {
                            Value::Null
                        },
                    })),
                    Err(error) => swatches.push(json!({
                        "brush": brush,
                        "color": color,
                        "path_index": path_index,
                        "ok": false,
                        "error": format!("{error}"),
                    })),
                }
            }
        }
    }
    let count = swatches.len();
    let skipped_reasons: Vec<&Value> = swatches
        .iter()
        .filter_map(|entry| entry.get("image_skipped"))
        .filter(|reason| !reason.is_null())
        .collect();
    let ok_n = swatches
        .iter()
        .filter(|s| s.get("ok") == Some(&Value::Bool(true)))
        .count();
    Ok(json!({
        "ok": ok_n == count,
        "all_ok": ok_n == count,
        "swatches": swatches,
        "count": count,
        "ok_count": ok_n,
        "fail_count": count - ok_n,
        "image_skipped_count": skipped_reasons.len(),
        "image_skipped": if skipped_reasons.is_empty() {
            Value::Null
        } else {
            json!(skipped_reasons)
        },
        "note": "试笔触：不写文档、不生成 atom（可放心试）。满意之后用同一组参数调 brush_stroke 真画；两者共用同一条落笔实现。"
    }))
}
pub(super) fn write_list_assets(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let kind = require_str(args, "kind")?;
    let entries = ctx.workspace.list_assets(&kind)?;
    let mut items = asset_entries_to_json(&entries);
    if kind == "brush" {
        for item in items.iter_mut() {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_lowercase();
            let mut tags: Vec<&str> = Vec::new();
            for (tag, needles) in BRUSH_TAG_HINTS {
                if needles.iter().any(|needle| name.contains(needle)) {
                    tags.push(tag);
                }
            }
            if let Some(object) = item.as_object_mut() {
                object.insert("tags".to_owned(), json!(tags));
            }
        }
    }
    if let Some(wanted) = optional_str(args, "tag") {
        let wanted = wanted.to_lowercase();
        items.retain(|item| {
            item.get("tags")
                .and_then(Value::as_array)
                .map(|tags| tags.iter().any(|tag| tag.as_str() == Some(wanted.as_str())))
                .unwrap_or(false)
        });
    }
    let can_import = ctx.workspace.asset_dir(&kind).is_ok();
    Ok(json!({
        "kind": kind,
        "count": items.len(),
        "tag_source": if kind == "brush" { json!("name") } else { Value::Null },
        "can_import": can_import,
        "hint": if !can_import {
            "纯内存模式 ⇒ 只能看到内置资产；要导入或抓取，请给服务器 --root（工作区目录）"
        } else if items.is_empty() {
            "这一类还没有资产 ⇒ 用 import_asset 导入，或跑 scripts/fetch-textures.sh 抓 CC0 纹理"
        } else {
            "source=bundled 随发行包发布；source=cache 是本地导入/抓取的（同名时后者生效）"
        },
        "assets": items,
    }))
}

pub(super) const BRUSH_TAG_HINTS: &[(&str, &[&str])] = &[
    ("fur", &["fur", "hair", "bristle", "pelt"]),
    ("feather", &["feather", "plume", "wing"]),
    ("ink", &["ink", "sumi", "pen", "caligraph"]),
    ("pencil", &["pencil", "graphite", "charcoal", "crayon"]),
    (
        "paint",
        &[
            "paint",
            "oil",
            "acrylic",
            "gouache",
            "watercolor",
            "watercolour",
        ],
    ),
    ("marker", &["marker", "felt", "chisel", "brushpen"]),
    (
        "texture",
        &[
            "texture", "grain", "noise", "paper", "canvas", "sponge", "splatter",
        ],
    ),
    ("airbrush", &["airbrush", "spray", "soft", "blur", "smoke"]),
    (
        "pattern",
        &["pattern", "stamp", "star", "dot", "hatch", "line"],
    ),
    ("eraser", &["eras", "wipe", "clean"]),
];

pub(super) fn write_import_asset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let kind = require_str(args, "kind")?;
    let name = require_str(args, "name")?;
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut given: Vec<&str> = Vec::new();
    if optional_str(args, "path").is_some() {
        given.push("path");
    }
    if args.get("blob").is_some_and(|value| !value.is_null()) {
        given.push("blob");
    }
    if args.get("data_base64").and_then(Value::as_str).is_some() {
        given.push("data_base64");
    }
    crate::file_source::check_exclusive(&given)?;
    let bytes = if let Some(path) = optional_str(args, "path") {
        if let Some(scheme) = crate::file_source::url_scheme(&path) {
            return Err(YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!(
                    "path 的 scheme 不支持：{scheme}://（本地文件请直接给路径，不要用 file://）"
                )),
            ));
        }
        let (bytes, _resolved) = crate::file_source::resolve_local_path(
            &path,
            ctx.workspace.root_path(),
            crate::file_source::max_upload_bytes(),
        )?;
        bytes
    } else if let Some(blob) = args.get("blob") {
        let hash_text = blob
            .get("blob_hash")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    "blob 里缺少 blob_hash ⇒ 形如 {blob_hash,size,mime_type}"
                )
            })?;
        let hash: yanshi_core::BlobHash = hash_text
            .parse()
            .map_err(|_| err_detail!(InvalidArgument, format!("blob_hash 不合法：{hash_text}")))?;
        ctx.workspace.store().get(&hash)?
    } else if let Some(bytes) = crate::file_source::decode_base64_param(
        args,
        "data_base64",
        crate::file_source::max_upload_bytes(),
    )? {
        bytes
    } else {
        return Err(missing("path、blob 或 data_base64"));
    };
    let written = ctx
        .workspace
        .import_asset(&kind, &name, &bytes, overwrite)?;
    Ok(json!({
        "ok": true,
        "kind": kind,
        "name": name,
        "bytes": bytes.len(),
        "path": written.display().to_string(),
        "hint": "已进工作区缓存 ⇒ list_assets 立刻能看到；它不进 git ✓，也不会随发行包发布 ✓",
    }))
}

pub(super) fn asset_entries_to_json(entries: &[crate::service::TextureEntry]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            let extension = entry
                .name
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .unwrap_or_default();
            json!({
                "name": entry.name,
                "bytes": entry.bytes,
                "source": entry.source,
                "format": extension,
                "category": asset_category(&entry.name),
                "usable": entry.usable,
            })
        })
        .collect()
}

pub(super) fn asset_category(name: &str) -> &'static str {
    for category in ["classic", "deevad", "ramon", "brushkit"] {
        if name.starts_with(category) {
            return match category {
                "classic" => "classic",
                "deevad" => "deevad",
                "ramon" => "ramon",
                _ => "brushkit",
            };
        }
    }
    "其他"
}

pub(super) fn write_list_textures(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let dir = optional_str(args, "dir");
    let entries = ctx.workspace.list_textures(dir.as_deref())?;
    let items = asset_entries_to_json(&entries);
    Ok(json!({
        "dir": dir.unwrap_or_else(|| "textures".to_string()),
        "count": items.len(),
        "hint": if items.is_empty() {
            "没有可用纹理 ⇒ 跑 scripts/fetch-textures.sh --root <工作区> 抓取 CC0 纹理（默认来自 ambientCG ✓）"
        } else {
            "usable=true 的才能直接导入（内核解 PNG/JPEG ✓）；source=bundled 随发行包发布，source=cache 是本地抓的"
        },
        "textures": items,
    }))
}
