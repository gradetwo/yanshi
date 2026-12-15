//! 文本绘制、区域填充、通用绘图/描边与对象属性更新工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn read_list_fonts(_ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let db = crate::fonts::database(&[std::path::PathBuf::from("assets/fonts")]);
    let families = crate::fonts::families(db);
    Ok(json!({
        "fonts": families.iter().map(|f| json!({ "family": f })).collect::<Vec<_>>(),
        "count": families.len(),
    }))
}

pub(super) fn write_draw_text_with_font(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    family: &str,
) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?.to_owned();
    let data = require_object(args, "data")?;
    let text = data.get("text").and_then(Value::as_str).unwrap_or_default();
    if text.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            "data.text 不能为空（真字体那条路也要有文本 ✓）"
        ));
    }
    if text.contains('\n') {
        return Err(err_detail!(InvalidArgument, "真字体路径只支持单行文本（含换行符 \\n 时响亮拒绝 ⇒ 多行请分行调用，或用 font=builtin）"));
    }
    let size = data
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(24.0)
        .max(1.0) as f32;
    let align = data
        .get("align")
        .and_then(Value::as_str)
        .unwrap_or("left")
        .to_owned();
    let color = parse_color_arg(data.get("color"), "data.color").unwrap_or([0, 0, 0, 255]);
    let (pos_x, pos_y) = data
        .get("position")
        .map(parse_position)
        .unwrap_or((0.0, 0.0));
    let position = (pos_x.round() as i64, pos_y.round() as i64);
    let db = crate::fonts::database(&[std::path::PathBuf::from("assets/fonts")]);
    let layout = crate::fonts::layout_text(db, text, family, size, &align).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("找不到字体族「{family}」⇒ 先用 list_fonts 看有哪些可用（builtin 是内置位图图集 ✓）"))
    })?;
    let (width, height, rgba) = crate::fonts::rasterize_layout(&layout, color);
    let (anchor_x, anchor_y, anchor) =
        crate::fonts::text_anchor(&layout, (position.0 as f64, position.1 as f64), &align);
    let mut subset_blob: Option<String> = None;
    let mut subset_format: Option<&str> = None;
    let mut fallback_reason: Option<&str> = None;
    if crate::fonts::is_subset_allowlisted(family) {
        match crate::fonts::subset_layout(&layout) {
            Some(bytes) if bytes.len() <= crate::fonts::SUBSET_MAX_BYTES => {
                let hash = ctx.workspace.store().put(&bytes)?;
                subset_blob = Some(hash.to_string());
                subset_format = Some("ttf");
            }
            Some(_) => {
                fallback_reason = Some("subset_too_large");
            }
            None => {
                fallback_reason = Some("font_unavailable");
            }
        }
    } else {
        fallback_reason = Some("font_license_unknown");
    }
    let text_svg = subset_blob.is_some();
    let provenance = json!({
        "text": text,
        "font": family,
        "size": size,
        "font_size_svg": crate::fonts::effective_font_size(&layout),
        "color_rgba": [color[0], color[1], color[2], color[3]],
        "align": align,
        "position": [position.0, position.1],
        "baseline": {"x": anchor_x, "y": anchor_y},
        "anchor": anchor,
        "units_per_em": layout.units_per_em,
        "line_height_units": layout.line_height_units,
        "subset_blob": subset_blob,
        "subset_format": subset_format,
        "fallback_reason": fallback_reason,
    });
    let hash = ctx.workspace.store().put(&rgba)?;
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let import_args = json!({
        "layer_id": layer_id,
        "object_id": object_id,
        "bitmap": { "blob_hash": hash, "size": rgba.len(), "mime_type": "image/x-yanshi-raw" },
        "region": { "x": position.0, "y": position.1, "w": width, "h": height },
        "text_provenance": provenance,
    });
    let mut reply = write_import_image(ctx, &import_args)?;
    if let Some(map) = reply.as_object_mut() {
        map.insert("font".to_owned(), json!(family));
        map.insert("rasterized".to_owned(), json!(true));
        map.insert("font_pixels".to_owned(), json!([width, height]));
        map.insert("text_svg".to_owned(), json!(text_svg));
        map.insert("position".to_owned(), json!([position.0, position.1]));
        map.insert(
            "text_fallback_reason".to_owned(),
            fallback_reason.map_or(Value::Null, |reason| json!(reason)),
        );
        map.insert(
            "note".to_owned(),
            json!("真字体在服务端栅格化成位图（引擎渲染用）+ 记文本溯源 ⇒ export_svg 出真 <text>（子集已嵌入时）；要可编辑文本用 font=builtin"),
        );
    }
    Ok(reply)
}

pub(super) fn require_non_empty_points(args: &Value) -> Result<()> {
    let Some(points) = args
        .get("data")
        .and_then(|data| data.get("points"))
        .and_then(Value::as_array)
    else {
        return Ok(());
    };
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "data.points 不能为空数组"));
    }
    Ok(())
}

pub(super) fn write_fill_region(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let shape = require_object(args, "shape")?;
    let color = match args.get("color").cloned() {
        Some(color) => color,
        None if args.get("texture").and_then(Value::as_object).is_some() => {
            json!([0.0, 0.0, 0.0, 255.0])
        }
        None => {
            return Err(err_detail!(
                InvalidArgument,
                "缺少 color（{r,g,b,a} 或 #rrggbb）⇒ 纯色填充必填；给了 texture 时可省略"
                    .to_string()
            ));
        }
    };
    let mut texture = match args.get("texture") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text == "smooth" => None,
        Some(value @ Value::Object(_)) => {
            match value.get("type").and_then(Value::as_str) {
                Some("bitmap") | Some("region") => {
                    let patch = value.get("patch").and_then(Value::as_u64).unwrap_or(24);
                    let overlap = value.get("overlap").and_then(Value::as_u64).unwrap_or(6);
                    let candidates = value
                        .get("candidates")
                        .and_then(Value::as_u64)
                        .unwrap_or(200);
                    if !(4..=256).contains(&patch) {
                        bail_invalid!("texture.patch 必须在 4..=256（像素），得到 {patch}");
                    }
                    if overlap >= patch {
                        bail_invalid!("texture.overlap 必须小于 patch（否则块无法推进），得到 overlap={overlap} / patch={patch}");
                    }
                    if !(1..=4096).contains(&candidates) {
                        bail_invalid!("texture.candidates 必须在 1..=4096，得到 {candidates}");
                    }
                    match value.get("seam").and_then(Value::as_str) {
                        None | Some("linear") => {}
                        Some("min_error") => {}
                        Some(other) => {
                            bail_invalid!(
                                "texture.seam 只能是 linear（min_error 尚未实现），得到 {other:?}"
                            );
                        }
                    }
                    if let Some(ramp) = value.get("brightness_ramp") {
                        let ramp = ramp.as_object().ok_or_else(|| {
                            err_detail!(
                                InvalidArgument,
                                "texture.brightness_ramp 必须是对象 {axis, at_start, at_end}"
                                    .to_string()
                            )
                        })?;
                        let axis = ramp.get("axis").and_then(Value::as_str).unwrap_or("x");
                        if axis != "x" && axis != "y" {
                            bail_invalid!(
                                "texture.brightness_ramp.axis 只能是 x / y，得到 {axis:?}"
                            );
                        }
                        for name in ["at_start", "at_end"] {
                            match ramp.get(name) {
                                None => {}
                                Some(Value::Number(_)) => {
                                    let v = ramp[name].as_f64().unwrap_or(0.0);
                                    if !(0.0..=255.0).contains(&v) {
                                        bail_invalid!("texture.brightness_ramp.{name} 必须在 0..=255（亮度），得到 {v}");
                                    }
                                }
                                Some(other) => {
                                    bail_invalid!("texture.brightness_ramp.{name} 必须是数字（0..=255 亮度），得到 {other}");
                                }
                            }
                        }
                    }
                    if value
                        .get("brightness_match")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        return Err(err_detail!(InvalidArgument, "texture.brightness_match（按位置的源亮度匹配）**暂不可用** ⇒ 实测：同一次填充会渲染**多趟**，**整层那一趟**能读到目标下方的墙 ✓、**对象级那一趟读不到**（自建缓冲）✗ ⇒ 而采样/导出读的是**后一趟** ✗ ⇒ 亮度项**实际不参与**（实测「开/关」结果完全相同 ✗）⇒ 所以现在**拒绝**这个键，而不是给一个不生效的旋钮 ✗" .to_string()));
                    }
                    match value.get("mode").and_then(Value::as_str) {
                        None | Some("tile") => {}
                        Some("patch") => {}
                        Some(other) => {
                            bail_invalid!(
                                "texture.mode 只能是 tile（patch 尚未实现），得到 {other:?}"
                            );
                        }
                    }
                    let is_region = value.get("type").and_then(Value::as_str) == Some("region");
                    let allowed: &[&str] = if is_region {
                        &[
                            "type",
                            "source",
                            "min_distance",
                            "min_distance_from_target",
                            "jitter",
                            "layer_id",
                            "mode",
                            "patch",
                            "overlap",
                            "candidates",
                            "seam",
                            "brightness_match",
                            "brightness_ramp",
                        ]
                    } else {
                        &[
                            "type",
                            "blob",
                            "blob_hash",
                            "source",
                            "width",
                            "height",
                            "mime_type",
                            "min_distance",
                            "min_distance_from_target",
                            "jitter",
                            "mode",
                            "patch",
                            "overlap",
                            "candidates",
                            "seam",
                            "brightness_match",
                            "brightness_ramp",
                        ]
                    };
                    if let Some(object) = value.as_object() {
                        for key in object.keys() {
                            if !allowed.contains(&key.as_str()) {
                                let hint = match key.as_str() {
                                    "blobhash" | "blobHash" | "blob-hash" => {
                                        " ⇒ 你是想写 `blob_hash` 吗？"
                                    }
                                    "mime" | "mimeType" | "mime-type" => {
                                        " ⇒ 你是想写 `mime_type` 吗？"
                                    }
                                    "mindistance" | "minDistance" => {
                                        " ⇒ 你是想写 `min_distance` 吗？"
                                    }
                                    _ => "",
                                };
                                bail_invalid!("texture 里有未知键 `{key}`（{}{}）⇒ 可用键：{} ⇒ 拼错的键**不会被静默忽略** ✓（静默忽略会让参数「看起来设了却没生效」✗）", if is_region { "region 形态" } else { "bitmap 形态" }, hint, allowed.join(" / "));
                            }
                        }
                    }
                }
                other => {
                    bail_invalid!("texture.type 只能是 bitmap 或 region，得到 {other:?}");
                }
            }
            Some(value.clone())
        }
        Some(other) => {
            bail_invalid!(
                "texture 必须是对象（{{\"type\":\"bitmap\",…}}）或缺省/\"smooth\"，得到 {other}"
            );
        }
    };
    let kind = shape
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| shape.get("kind").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if shape.get("subpaths").is_some() || shape.get("d").is_some() {
                "path".to_owned()
            } else {
                "rect".to_owned()
            }
        });
    {
        const SHAPE_KEYS: &[&str] = &[
            "type",
            "kind",
            "bbox",
            "x",
            "y",
            "w",
            "h",
            "width",
            "height",
            "cx",
            "cy",
            "rx",
            "ry",
            "points",
            "subpaths",
            "d",
            "fill_rule",
            "feather",
            "radius",
            "round",
            "rotation",
            "opacity",
            "radius_x",
            "radius_y",
        ];
        if let Some(object) = shape.as_object() {
            for key in object.keys() {
                if !SHAPE_KEYS.contains(&key.as_str()) {
                    let hint = match key.as_str() {
                        "fether" | "freather" | "feathre" => " ⇒ 你是想写 `feather` 吗？",
                        "widht" | "with" | "widh" => " ⇒ 你是想写 `width` 吗？",
                        "heigth" | "hight" => " ⇒ 你是想写 `height` 吗？",
                        "fillrule" | "fillRule" => " ⇒ 你是想写 `fill_rule` 吗？",
                        "subpath" | "subPath" => " ⇒ 你是想写 `subpaths` 吗？",
                        _ => "",
                    };
                    bail_invalid!("shape 里有未知键 `{key}`{hint}（形态 {}）⇒ 可用键：{} ⇒ 这个键**不会被静默忽略** ✓（静默忽略会让参数「看起来设了却没生效」✗）", kind, SHAPE_KEYS.join(" / "));
                }
            }
        }
    }
    let number =
        |key: &str, default: f64| shape.get(key).and_then(Value::as_f64).unwrap_or(default);
    let feather = shape
        .get("feather")
        .and_then(Value::as_f64)
        .or_else(|| args.get("feather").and_then(Value::as_f64))
        .unwrap_or(0.0)
        .max(0.0);
    let geometry = match kind.as_str() {
        "rect" => json!({
            "kind": "rect",
            "bbox": {
                "x": number("x", 0.0),
                "y": number("y", 0.0),
                "w": shape.get("width").and_then(Value::as_f64).unwrap_or_else(|| number("w", 0.0)),
                "h": shape.get("height").and_then(Value::as_f64).unwrap_or_else(|| number("h", 0.0)),
            },
            "feather": feather,
        }),
        "ellipse" => {
            let (cx, cy) = (number("cx", 0.0), number("cy", 0.0));
            let (rx, ry) = (number("rx", 0.0), number("ry", 0.0));
            json!({
                "kind": "ellipse",
                "bbox": {"x": cx - rx, "y": cy - ry, "w": rx * 2.0, "h": ry * 2.0},
                "feather": feather,
            })
        }
        "polygon" => {
            let points = shape.get("points").cloned().ok_or_else(|| {
                err_detail!(InvalidArgument, "polygon 需要 points（[[x,y], …]）".to_string())
            })?;
            let array = points.as_array().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("polygon 的 points 必须是**数组的数组** `[[x, y], …]` ⇒ 收到的是 {points} ⇒ 字典点 `{{'x': …, 'y': …}}` 不受支持（以前会被静默接受、然后渲染器跳过 ⇒ 画面里「没有这个形状」而 API 却报 ok:true ✗）"))
            })?;
            if array.len() < 3 {
                bail_invalid!("polygon 至少需要 3 个点（收到 {} 个）⇒ 形状 `[[x, y], …]`", array.len());
            }
            for (index, point) in array.iter().enumerate() {
                let pair = point.as_array().ok_or_else(|| {
                    err_detail!(InvalidArgument, format!("points[{index}] 必须是 `[x, y]` 这类**两个数的数组** ⇒ 收到的是 {point}"))
                })?;
                if pair.len() < 2 || pair[0].as_f64().is_none() || pair[1].as_f64().is_none() {
                    bail_invalid!("points[{index}] 必须是两个**数字** `[x, y]` ⇒ 收到的是 {point}");
                }
            }
            json!({"kind": "polygon", "points": points, "feather": feather})
        }
        "path" => {
            let fill_rule = shape
                .get("fill_rule")
                .and_then(Value::as_str)
                .unwrap_or("evenodd")
                .to_owned();
            let subpaths = if let Some(existing) = shape.get("subpaths") {
                existing.clone()
            } else if let Some(d) = shape.get("d").and_then(Value::as_str) {
                crate::tools::parse_svg_d(d).map_err(|reason| {
                    err_detail!(InvalidArgument, format!("`shape.d` 解析失败：{reason} ⇒ **路径语法**照 SVG 的 M/L/C/Q/H/V/Z （支持小写相对命令）✓"))
                })?
            } else {
                return Err(err_detail!(InvalidArgument, "`shape.type` 是 path ⇒ **必须给 `d`（SVG 路径字符串）或 `subpaths`** ✓".to_owned()));
            };
            json!({
                "kind": "path",
                "subpaths": subpaths,
                "fill_rule": fill_rule,
                "feather": feather,
            })
        }
        other => {
            return Err(err_detail!(InvalidArgument, format!("未知形状 {other} ⇒ **`fill_region` 的 `shape` 接受 rect / ellipse / polygon / path** ✓（path 给 `d` 或 `subpaths`，`fill_rule` 可选 evenodd/nonzero）")))
        }
    };
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let color = if let Some(object) = color.as_object() {
        let all_linear = ["r", "g", "b", "a"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_f64))
            .all(|f| f <= 1.0);
        let opaque = if all_linear { 1.0 } else { 255.0 };
        let mut existing_a = object.get("a").and_then(Value::as_f64).unwrap_or(opaque);
        if !all_linear && existing_a == 1.0 {
            existing_a = 255.0;
        }
        let alpha = existing_a * opacity;
        let mut copy = object.clone();
        copy.insert("a".to_string(), json!(alpha.clamp(0.0, opaque)));
        Value::Object(copy)
    } else if let Some(items) = color.as_array() {
        let mut copy: Vec<Value> = items.clone();
        let all_linear = copy.iter().all(|v| v.as_f64().is_some_and(|f| f <= 1.0));
        let opaque = if all_linear { 1.0 } else { 255.0 };
        let mut existing = copy.get(3).and_then(Value::as_f64).unwrap_or(opaque);
        if !all_linear && existing == 1.0 {
            existing = 255.0;
        }
        let alpha = (existing * opacity).clamp(0.0, opaque);
        if copy.len() >= 4 {
            copy[3] = json!(alpha);
        } else {
            while copy.len() < 3 {
                copy.push(json!(0.0));
            }
            copy.push(json!(alpha));
        }
        Value::Array(copy)
    } else if color.is_string() {
        let [r, g, b, a] = parse_colour_value(&color, "color")?;
        json!({
            "r": r,
            "g": g,
            "b": b,
            "a": (a as f64 * opacity).round().clamp(0.0, 255.0)
        })
    } else {
        color
    };
    let mut texture_from_region = false;
    let mut texture_region_layer: Option<String> = None;
    if let Some(spec) = texture.clone() {
        if spec.get("type").and_then(Value::as_str) == Some("region") {
            let source = spec
                .get("source")
                .and_then(yanshi_core::Bbox::from_value)
                .ok_or_else(|| {
                    err_detail!(
                        InvalidArgument,
                        "texture.type=region 需要 source（{x,y,w,h}：从文档哪块取纹理）"
                            .to_string()
                    )
                })?;
            if source.w <= 0.0 || source.h <= 0.0 {
                return Err(err_detail!(
                    InvalidArgument,
                    "texture.source 面积为 0（宽高都要 > 0）⇒ region 取不到任何像素".to_string()
                ));
            }
            let layer_scope = spec
                .get("layer_id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .map(str::to_owned);
            let (_, _, raw) = match &layer_scope {
                Some(layer) => ctx
                    .workspace
                    .render_region_raw_layer(&ctx.doc_id, source, layer)?,
                None => ctx.workspace.render_region_raw(&ctx.doc_id, source)?,
            };
            let hash = ctx.workspace.store().put(&raw)?;
            let mut converted = json!({
                "type": "bitmap",
                "blob_hash": hash.as_str(),
                "source": {"x": source.x, "y": source.y, "w": source.w, "h": source.h},
                "width": source.w as u64,
                "height": source.h as u64,
                "mime_type": "image/x-yanshi-raw",
            });
            for key in [
                "min_distance",
                "min_distance_from_target",
                "jitter",
                "mode",
                "patch",
                "overlap",
                "candidates",
                "seam",
                "brightness_match",
            ] {
                if let Some(value) = spec.get(key) {
                    converted[key] = value.clone();
                }
            }
            texture_region_layer = layer_scope.clone();
            texture = Some(converted);
            texture_from_region = true;
        }
    }
    let mut texture_mime: Option<String> = None;
    let mut texture_jitter: f64 = 0.0;
    if let Some(spec) = texture.as_mut() {
        texture_mime = Some(validate_texture_blob(ctx, spec)?);
        texture_jitter = match spec.get("jitter").and_then(Value::as_f64) {
            Some(value) if (0.0..=1.0).contains(&value) => value,
            Some(value) => {
                bail_invalid!("texture.jitter 必须在 0.0..=1.0（0 = 原样平铺，1 = 每块最多平移半块），得到 {value}");
            }
            None => 0.0,
        };
    }
    let mut texture_gap: Option<f64> = None;
    let mut texture_tiles: Option<f64> = None;
    let mut texture_warnings: Vec<String> = Vec::new();
    if let Some(spec) = &texture {
        let target = geometry
            .get("bbox")
            .and_then(yanshi_core::Bbox::from_value)
            .or_else(|| {
                yanshi_render::object::parse_path_subpaths(&geometry)
                    .ok()
                    .and_then(|parsed| yanshi_render::object::path_control_bbox(&parsed.subpaths))
                    .map(|(x, y, w, h)| yanshi_core::Bbox::new(x, y, w, h))
            })
            .ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    "纹理填充需要目标形状能解析出 bbox（rect/ellipse/polygon 都有）".to_string()
                )
            })?;
        let source = spec
            .get("source")
            .and_then(yanshi_core::Bbox::from_value)
            .ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    "texture 缺少 source（{x,y,w,h}，源矩形，文档坐标）".to_string()
                )
            })?;
        let gap = rect_gap(&source, &target);
        let min_distance = spec
            .get("min_distance")
            .or_else(|| spec.get("min_distance_from_target"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0);
        if gap < min_distance {
            bail_invalid!("texture.source 离目标太近：间距 {gap:.1}px < min_distance {min_distance:.1}px ⇒ 会采到边缘过渡色（外部 `test1` 的红褐竖痕就是这么来的）⇒ 把 source 挪远，或显式把 min_distance 调小（缺省 0 = 不拦）");
        }
        texture_gap = Some(gap);
        if spec.get("mode").and_then(Value::as_str) == Some("patch") {
            let patch = spec.get("patch").and_then(Value::as_u64).unwrap_or(24) as f64;
            let width = spec.get("width").and_then(Value::as_u64).unwrap_or(0) as f64;
            let height = spec.get("height").and_then(Value::as_u64).unwrap_or(0) as f64;
            let pool = (width - patch + 1.0).max(1.0) * (height - patch + 1.0).max(1.0);
            if pool < 64.0 {
                texture_warnings.push(format!(
                    "`mode:patch` 的**候选池只有 {pool:.0} 个位置**（源图 {width:.0}×{height:.0}、patch={patch:.0}）\
                     ⇒ 合成的「块选择」会反复落在少数几种 ⇒ **棋盘格 / 人形**（外部第 81 次实测 ✗）\
                     ⇒ 建议：① 源区取**大**一些（他们的草地整块约 260×180 ✓）；② 或把 `patch` 调到 8~12 ✓"
                ));
            }
        }
        let tiles = (target.w * target.h) / (source.w * source.h).max(f64::MIN_POSITIVE);
        texture_tiles = Some(tiles);
        if tiles >= 12.0 {
            texture_warnings.push(format!(
                "纹理源块会被平铺约 {tiles:.0} 次 ⇒ 源里的**特征图案**会被反复复制（外部第 78 次实测的\"图案重复\" ✗）\
                 ⇒ 建议：① 源块取 **30~50px** 的**同质区**（无花/石头/人物残影 ✓）；② 把 `jitter` 调到 0.3~0.85 ✓；\
                 ③ 源块离洞 ≥ `min_distance`（缺省 25px）✓"
            ));
        }
    }
    let mut data = json!({"geometry": geometry, "color": color});
    if let Some(texture) = &texture {
        data["texture"] = texture.clone();
    }
    let drawn = write_draw(
        ctx,
        &json!({
            "layer_id": layer_id,
            "data": data,
        }),
        AtomKind::DrawShape,
    )?;
    let texture_out = match (&texture, texture_gap) {
        (Some(spec), Some(gap)) => json!({
            "type": "bitmap",
            "mode": spec.get("mode").and_then(Value::as_str).unwrap_or("tile"),
            "brightness_match": spec
                .get("brightness_match")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            "brightness_ramp": spec.get("brightness_ramp").cloned().unwrap_or(Value::Null),
            "seam": spec.get("seam").and_then(Value::as_str).unwrap_or("linear"),
            "source_gap_px": gap,
            "mime_type": texture_mime.clone().unwrap_or_default(),
            "jitter": texture_jitter,
            "tiles": texture_tiles,
            "from_region": texture_from_region,
            "layer_id": texture_region_layer,
        }),
        _ => Value::Null,
    };
    let mut response = json!({
        "ok": true,
        "shape": kind,
        "opacity": opacity,
        "texture": texture_out,
        "drawn": drawn,
    });
    if !texture_warnings.is_empty() {
        response["warnings"] = json!(texture_warnings);
    }
    Ok(response)
}

pub(super) fn validate_texture_blob(ctx: &mut ToolContext<'_>, spec: &mut Value) -> Result<String> {
    let hash_text = spec
        .get("blob_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "texture 缺少 blob_hash（源位图的内容哈希）".to_string()
            )
        })?
        .to_string();
    let hash: yanshi_core::BlobHash = hash_text.parse().map_err(|_| {
        err_detail!(
            InvalidArgument,
            format!("texture.blob_hash 非法：{hash_text}")
        )
    })?;
    let bytes = ctx.workspace.store().get(&hash).map_err(|_| {
        err_detail!(
            ReferenceNotFound,
            format!("texture.blob_hash 指向的 blob 不在存储里：{hash_text} ⇒ 先用 put_blob 上传")
        )
    })?;
    let (width, height) = (
        spec.get("width").and_then(Value::as_u64).unwrap_or(0) as usize,
        spec.get("height").and_then(Value::as_u64).unwrap_or(0) as usize,
    );
    if width == 0 || height == 0 {
        return Err(err_detail!(
            InvalidArgument,
            "texture 缺少 width/height（源位图的像素尺寸，用来校验字节数 ✓）".to_string()
        ));
    }
    let declared = spec
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or("image/x-yanshi-raw")
        .to_string();
    let png_magic = bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let effective = if declared == "image/x-yanshi-raw" && png_magic {
        "image/png".to_string()
    } else {
        declared.clone()
    };
    match effective.as_str() {
        "image/x-yanshi-raw" => {
            let want = width * height * 4;
            if bytes.len() != want {
                bail_invalid!("texture.blob_hash 的字节数与 raw RGBA 不符：按 {}×{}×4 应为 {want} 字节，                         实际 {} 字节 ⇒ 若这是一张 **PNG**，请给 `mime_type:\"image/png\"`                         （也可省略 mime，我会按文件头认出它 ✓）；否则请上传 raw RGBA", width, height, bytes.len());
            }
        }
        "image/png" => {
            let Some((pw, ph, _)) = yanshi_render::png::decode_png(&bytes) else {
                bail_invalid!(
                    "texture.blob_hash 声明为 image/png 但**解不开**（{} 字节）⇒ 检查上传的字节",
                    bytes.len()
                );
            };
            if (pw as usize, ph as usize) != (width, height) {
                bail_invalid!("texture.blob_hash 的 PNG 尺寸是 {pw}×{ph}，与 width/height 声明的 {width}×{height} 不符");
            }
        }
        other => {
            bail_invalid!("texture.blob_hash 的 mime_type 只支持 image/x-yanshi-raw（raw RGBA）与 image/png，得到 {other}");
        }
    }
    if effective != declared {
        if let Some(object) = spec.as_object_mut() {
            object.insert("mime_type".to_owned(), json!(effective));
        }
    }
    Ok(effective)
}

pub(super) fn rect_gap(a: &yanshi_core::Bbox, b: &yanshi_core::Bbox) -> f64 {
    let dx = (a.x - b.right()).max(b.x - a.right()).max(0.0);
    let dy = (a.y - b.bottom()).max(b.y - a.bottom()).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

pub(super) struct EvidenceBefore {
    /// 取证用的区域（整数对齐，已按画布裁剪）。
    bbox: Bbox,
    /// 渲染返回的宽。
    width: u32,
    /// 渲染返回的高。
    height: u32,
    /// 行主序 RGBA8，`width × height × 4`。
    pixels: Vec<u8>,
}

pub(super) struct DrawEvidence {
    /// 对象覆盖（tile 里 alpha>0 的像素，含画布外）；erase 例外：实际擦除的像素
    painted: usize,
    /// 画布内的对象覆盖；erase 例外：同 `painted`（区域比较只覆盖画布内）。
    clipped: usize,
    /// 画布内的足迹（对 draw 恒等于 `clipped`；erase 同 `clipped`）。
    footprint: usize,
    /// 画布内覆盖像素的 alpha 之和（Σalpha，与 `brush_stroke` 的 `ink_mass` 同口径）。
    ink_mass: u64,
    /// 合成后 RGB 单通道最大差（alpha 不参与）。
    max_delta: u8,
    /// 差值分布（只统计覆盖到的像素）。
    distribution: DeltaDistribution,
}

pub(super) fn align_bbox(bbox: Bbox) -> Bbox {
    let x0 = bbox.x.floor();
    let y0 = bbox.y.floor();
    let x1 = bbox.right().ceil();
    let y1 = bbox.bottom().ceil();
    Bbox::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
}

pub(super) fn points_bbox(data: &Value) -> Option<Bbox> {
    let points = data.get("points")?.as_array()?;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for point in points {
        let Some(pair) = point.as_array() else {
            continue;
        };
        let (Some(x), Some(y)) = (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) else {
            continue;
        };
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if !min_x.is_finite() {
        return None;
    }
    Some(Bbox::new(min_x, min_y, max_x - min_x, max_y - min_y))
}

pub(super) fn draw_evidence_bbox(data: &Value, kind: AtomKind) -> Option<Bbox> {
    let expand = |bbox: Bbox, margin: f64| {
        Bbox::new(
            bbox.x - margin,
            bbox.y - margin,
            bbox.w + 2.0 * margin,
            bbox.h + 2.0 * margin,
        )
    };
    match kind {
        AtomKind::DrawStroke => {
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(4.0);
            points_bbox(data).map(|bbox| expand(bbox, size + 1.0))
        }
        AtomKind::Erase => {
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
            points_bbox(data).map(|bbox| expand(bbox, size + 1.0))
        }
        AtomKind::DrawShape => {
            let margin = data
                .get("stroke_width")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(0.0)
                / 2.0
                + data
                    .get("geometry")
                    .and_then(|g| g.get("feather"))
                    .or_else(|| data.get("feather"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .max(0.0)
                + 1.0;
            let base = data
                .get("geometry")
                .and_then(|g| g.get("bbox"))
                .or_else(|| data.get("bbox"))
                .and_then(|value| parse_bbox(value).ok())
                .or_else(|| {
                    let mut flat = Vec::new();
                    let subpaths = data.get("geometry")?.get("subpaths")?.as_array()?;
                    for subpath in subpaths {
                        if let Some(start) = subpath.get("start") {
                            flat.push(start.clone());
                        }
                        for segment in subpath
                            .get("segments")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            for key in ["to", "c1", "c2"] {
                                if let Some(point) = segment.get(key) {
                                    flat.push(point.clone());
                                }
                            }
                        }
                    }
                    points_bbox(&json!({ "points": flat }))
                })?;
            Some(expand(base, margin))
        }
        AtomKind::Fill => data
            .get("bbox")
            .and_then(|value| parse_bbox(value).ok())
            .map(|bbox| expand(bbox, 1.0)),
        AtomKind::DrawText => {
            let (px, py) = data
                .get("position")
                .map(|value| {
                    if let Some(pair) = value.as_array() {
                        (
                            pair.first().and_then(Value::as_f64).unwrap_or(0.0),
                            pair.get(1).and_then(Value::as_f64).unwrap_or(0.0),
                        )
                    } else {
                        (
                            value.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                            value.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                        )
                    }
                })
                .or_else(|| {
                    data.get("bbox")
                        .and_then(Bbox::from_value)
                        .map(|b| (b.x, b.y))
                })?;
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
            let len = data
                .get("text")
                .and_then(Value::as_str)
                .map(str::chars)
                .map(Iterator::count)
                .unwrap_or(0) as f64;
            Some(Bbox::new(
                px - len * size,
                py - size,
                (2.0 * len * size).max(1.0),
                3.0 * size,
            ))
        }
        _ => None,
    }
}

pub(super) fn draw_evidence_capture(
    ctx: &mut ToolContext<'_>,
    data: &Value,
    kind: AtomKind,
) -> (Option<EvidenceBefore>, Option<String>) {
    if ctx.silent {
        return (
            None,
            Some(
                "静默调用不渲染：取证字段不提供（silent 批量不产生额外渲染；要取证请用非静默调用，或用 get_render_status / sample_colors 事后核对）"
                    .to_owned(),
            ),
        );
    }
    if !ctx.wait_for_render {
        return (
            None,
            Some(
                "wait_for_render=false 时不渲染：取证字段不提供（本次调用不产生渲染；要取证请用缺省的 wait_for_render=true）"
                    .to_owned(),
            ),
        );
    }
    let Some(bbox) = draw_evidence_bbox(data, kind) else {
        return (
            None,
            Some("取证区域算不出来（该画法未建模包围盒）：本次调用不提供取证字段".to_owned()),
        );
    };
    let Some((canvas_w, canvas_h)) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
    else {
        return (None, Some("文档未打开：取证字段不提供".to_owned()));
    };
    let clipped = Bbox::new(
        bbox.x.max(0.0),
        bbox.y.max(0.0),
        (bbox.right().min(canvas_w as f64) - bbox.x.max(0.0)).max(0.0),
        (bbox.bottom().min(canvas_h as f64) - bbox.y.max(0.0)).max(0.0),
    );
    if clipped.is_empty() {
        return (
            None,
            Some("取证区域在画布外：本次调用不提供取证字段".to_owned()),
        );
    }
    let aligned = align_bbox(clipped);
    let started = std::time::Instant::now();
    let rendered = ctx.workspace.render_region_raw(&ctx.doc_id, aligned);
    ctx.time(Phase::Preview, started);
    match rendered {
        Ok((width, height, pixels)) => (
            Some(EvidenceBefore {
                bbox: aligned,
                width,
                height,
                pixels,
            }),
            None,
        ),
        Err(error) => (None, Some(format!("落笔前渲染失败：{error}"))),
    }
}

pub(super) fn compare_pixel_buffers(
    before: &[u8],
    after: &[u8],
) -> Option<(u8, DeltaDistribution)> {
    if before.len() != after.len() || before.len() % 4 != 0 {
        return None;
    }
    let mut max_delta = 0u8;
    let mut hist = [0u32; 256];
    for at in (0..before.len()).step_by(4) {
        let mut pixel_delta: u8 = 0;
        for channel in 0..3 {
            let diff = (i32::from(after[at + channel]) - i32::from(before[at + channel]))
                .unsigned_abs()
                .min(255) as u8;
            pixel_delta = pixel_delta.max(diff);
        }
        max_delta = max_delta.max(pixel_delta);
        if pixel_delta > 0 {
            hist[pixel_delta as usize] += 1;
        }
    }
    Some((max_delta, delta_distribution(&hist)))
}

pub(super) fn draw_evidence_compare(
    before: &EvidenceBefore,
    tile: (u32, u32, Vec<u8>),
    tile_bbox: Bbox,
    canvas: (u32, u32),
) -> Option<DrawEvidence> {
    let (tile_w, tile_h, tile_pixels) = tile;
    let (before_w, before_h) = (before.width, before.height);
    if tile_pixels.len() != (tile_w as usize) * (tile_h as usize) * 4
        || before.pixels.len() != (before_w as usize) * (before_h as usize) * 4
    {
        return None;
    }
    let tile_x0 = tile_bbox.x as i32;
    let tile_y0 = tile_bbox.y as i32;
    let before_x0 = before.bbox.x as i32;
    let before_y0 = before.bbox.y as i32;
    let mut composited = before.pixels.clone();
    let mut painted = 0usize;
    let mut clipped = 0usize;
    let mut ink_mass = 0u64;
    for j in 0..tile_h {
        for i in 0..tile_w {
            let at = ((j * tile_w + i) * 4) as usize;
            let alpha = i32::from(tile_pixels[at + 3]);
            if alpha == 0 {
                continue;
            }
            painted += 1;
            let doc_x = tile_x0 + i as i32;
            let doc_y = tile_y0 + j as i32;
            let in_canvas =
                doc_x >= 0 && doc_y >= 0 && doc_x < canvas.0 as i32 && doc_y < canvas.1 as i32;
            if !in_canvas {
                continue;
            }
            clipped += 1;
            ink_mass += alpha as u64;
            let bx = doc_x - before_x0;
            let by = doc_y - before_y0;
            if bx < 0 || by < 0 || bx >= before_w as i32 || by >= before_h as i32 {
                continue;
            }
            let old_at = ((by as u32 * before_w + bx as u32) * 4) as usize;
            for channel in 0..3 {
                composited[old_at + channel] = ((i32::from(tile_pixels[at + channel]) * alpha
                    + i32::from(before.pixels[old_at + channel]) * (255 - alpha))
                    / 255) as u8;
            }
        }
    }
    let (max_delta, distribution) = compare_pixel_buffers(&before.pixels, &composited)?;
    Some(DrawEvidence {
        painted,
        clipped,
        footprint: clipped,
        ink_mass,
        max_delta,
        distribution,
    })
}

pub(super) fn draw_evidence_compare_erase(
    before: &EvidenceBefore,
    after: (u32, u32, Vec<u8>),
) -> Option<DrawEvidence> {
    let (after_w, after_h, after_pixels) = after;
    if after_w != before.width
        || after_h != before.height
        || after_pixels.len() != before.pixels.len()
    {
        return None;
    }
    let (max_delta, distribution) = compare_pixel_buffers(&before.pixels, &after_pixels)?;
    let changed = distribution.changed_pixels as usize;
    Some(DrawEvidence {
        painted: changed,
        clipped: changed,
        footprint: changed,
        ink_mass: 0,
        max_delta,
        distribution,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn attach_draw_evidence(
    response: &mut Value,
    ctx: &mut ToolContext<'_>,
    result: &CommitResult,
    kind: AtomKind,
    layer_id: &str,
    object_id: &str,
    blend_non_normal: bool,
    before: Option<EvidenceBefore>,
    skip: Option<String>,
) {
    let attach_fields = |response: &mut Value, evidence: &DrawEvidence| {
        response["painted_pixels"] = json!(evidence.painted);
        response["painted_pixels_clipped"] = json!(evidence.clipped);
        response["ink_footprint_pixels"] = json!(evidence.footprint);
        response["ink_pixels"] = json!(evidence.footprint);
        response["ink_mass"] = json!(evidence.ink_mass);
        response["max_channel_delta"] = json!(evidence.max_delta);
        response["delta_regime"] = json!("canvas_base");
        response["delta_median"] = json!(evidence.distribution.median);
        response["delta_p90"] = json!(evidence.distribution.p90);
        response["delta_p99"] = json!(evidence.distribution.p99);
        response["changed_pixels"] = json!(evidence.distribution.changed_pixels);
        let (landed_reason, landed) = landed_reason(
            evidence.clipped as u64,
            evidence.footprint as u64,
            u64::from(evidence.max_delta),
        );
        response["landed"] = json!(landed);
        response["landed_reason"] = json!(landed_reason);
    };
    let set_nulls = |response: &mut Value, note: String| {
        for key in [
            "painted_pixels",
            "painted_pixels_clipped",
            "ink_footprint_pixels",
            "ink_pixels",
            "ink_mass",
            "max_channel_delta",
            "delta_regime",
            "delta_median",
            "delta_p90",
            "delta_p99",
            "changed_pixels",
            "landed",
            "landed_reason",
        ] {
            response[key] = Value::Null;
        }
        response["evidence_note"] = json!(note);
    };
    if let Some(reason) = skip {
        set_nulls(response, reason);
        return;
    }
    let Some(before) = before else {
        set_nulls(
            response,
            "取证未取到落笔前像素（内部原因）：本次调用不提供取证字段".to_owned(),
        );
        return;
    };
    let Some(dirty) = result.dirty_bbox else {
        set_nulls(
            response,
            "脏区为空：渲染器认为本笔不改像素（重复提交时 dirty_bbox 为空，见 duplicate 字段）"
                .to_owned(),
        );
        return;
    };
    let tile_bbox = align_bbox(Bbox::new(dirty[0], dirty[1], dirty[2], dirty[3]));
    if tile_bbox.x < before.bbox.x
        || tile_bbox.y < before.bbox.y
        || tile_bbox.right() > before.bbox.right()
        || tile_bbox.bottom() > before.bbox.bottom()
    {
        set_nulls(
            response,
            "脏区超出预渲染范围（包围盒估计偏小）：本次调用不提供取证字段".to_owned(),
        );
        return;
    }
    let Some((canvas_w, canvas_h)) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
    else {
        set_nulls(response, "文档未打开：取证字段不提供".to_owned());
        return;
    };
    if kind == AtomKind::Erase {
        let started = std::time::Instant::now();
        let after = ctx.workspace.render_region_raw(&ctx.doc_id, before.bbox);
        ctx.time(Phase::Preview, started);
        let after = match after {
            Ok(after) => after,
            Err(error) => {
                set_nulls(response, format!("落笔后渲染失败：{error}"));
                return;
            }
        };
        let Some(evidence) = draw_evidence_compare_erase(&before, after) else {
            set_nulls(
                response,
                "取证比对失败（像素缓冲尺寸不符）：本次调用不提供取证字段".to_owned(),
            );
            return;
        };
        attach_fields(response, &evidence);
        response["evidence_note"] = json!(
            "erase 口径：painted/clipped/footprint 是实际擦除的像素（落笔前/后区域比较），不是笔触几何足迹；ink_mass 恒 0（erase 不产墨）"
        );
        return;
    }
    let mut keep = BTreeSet::new();
    keep.insert(object_id.to_owned());
    let started = std::time::Instant::now();
    let tile = ctx
        .workspace
        .render_layer_objects_subset(&ctx.doc_id, tile_bbox, layer_id, &keep);
    ctx.time(Phase::Preview, started);
    let tile = match tile {
        Ok(tile) => tile,
        Err(error) => {
            set_nulls(response, format!("单对象渲染失败：{error}"));
            return;
        }
    };
    let Some(evidence) = draw_evidence_compare(&before, tile, tile_bbox, (canvas_w, canvas_h))
    else {
        set_nulls(
            response,
            "取证比对失败（像素缓冲尺寸不符）：本次调用不提供取证字段".to_owned(),
        );
        return;
    };
    attach_fields(response, &evidence);
    if blend_non_normal {
        response["evidence_note"] = json!(
            "混合模式非 Normal：max_channel_delta 按 Normal 合成估算（tile 与落笔前像素 source-over 合成）；painted/footprint 是对象自身覆盖，与混合模式无关"
        );
    }
}

pub(super) fn write_draw(ctx: &mut ToolContext<'_>, args: &Value, kind: AtomKind) -> Result<Value> {
    ctx.pending_label = optional_str(args, "label");
    ctx.pending_group_id = optional_str(args, "group_id");
    let layer_id = require_str(args, "layer_id")?;
    require_non_empty_points(args)?;
    let mut data = require_object(args, "data")?.clone();
    validate_colors(&data)?;
    validate_medium(&data)?;
    if kind == AtomKind::DrawShape {
        normalize_shape_bbox(&mut data);
        validate_shape_geometry(&data)?;
    }
    if kind == AtomKind::DrawStroke
        && matches!(
            layer_type_of(ctx, &layer_id),
            Ok(yanshi_core::LayerType::Vector)
        )
    {
        validate_vector_stroke_data(&layer_id, &data)?;
    }
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));

    let mut declared_type: Option<&'static str> = None;
    if kind == AtomKind::Fill {
        let region = data
            .get("region")
            .cloned()
            .or_else(|| data.get("bbox").cloned());
        let region = match region {
            Some(value) => value,
            None => {
                let document = ctx.workspace.document_mut(&ctx.doc_id)?;
                let (width, height) = (document.state().width, document.state().height);
                json!({"x": 0, "y": 0, "w": width, "h": height})
            }
        };
        let bbox = parse_bbox(&region).map_err(|_| {
            err_detail!(
                InvalidArgument,
                "fill 的 region 必须是 {x,y,w,h} 或 [x,y,w,h]"
            )
        })?;
        let object = data.as_object_mut().expect("data 已是对象");
        object.remove("region");
        object.insert(
            "bbox".to_owned(),
            serde_json::to_value(bbox).unwrap_or(Value::Null),
        );
        declared_type = Some("shape");
    }

    if kind == AtomKind::Erase {
        let has_points = data
            .get("points")
            .and_then(Value::as_array)
            .is_some_and(|points| !points.is_empty());
        if !has_points {
            let Some(region) = data.get("region") else {
                return Err(err_detail!(InvalidArgument, "erase 需要 data.points（沿路径擦）或 data.region（矩形擦，{x,y,w,h} 或 [x,y,w,h]）；两者都没有 ⇒ 这一笔什么也不会擦掉 ✗"));
            };
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(64.0);
            let points = region_erase_points(region, size)?;
            let object = data.as_object_mut().expect("data 已是对象");
            object.insert(
                "points".to_owned(),
                Value::Array(
                    points
                        .into_iter()
                        .map(|(x, y)| json!([x, y]))
                        .collect::<Vec<_>>(),
                ),
            );
            object.insert("size".to_owned(), json!(size));
            object.entry("hardness").or_insert_with(|| json!(1.0));
        }
    }

    let blend_non_normal = data
        .get("blend_mode")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode != "normal");
    let evidence_layer_id = layer_id.clone();
    let evidence_object_id = object_id.clone();
    let (evidence_before, evidence_skip) = draw_evidence_capture(ctx, &data, kind);

    let mut payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": data,
    });
    if let Some(declared) = declared_type {
        payload["type"] = json!(declared);
    }
    let result = ctx.commit(kind, payload)?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    attach_draw_evidence(
        &mut response,
        ctx,
        &result,
        kind,
        &evidence_layer_id,
        &evidence_object_id,
        blend_non_normal,
        evidence_before,
        evidence_skip,
    );
    Ok(response)
}

pub(super) fn region_erase_points(region: &Value, size: f64) -> Result<Vec<(f64, f64)>> {
    let bbox = parse_bbox(region).map_err(|_| {
        err_detail!(
            InvalidArgument,
            "erase 的 data.region 必须是 {x,y,w,h} 或 [x,y,w,h]"
        )
    })?;
    let step = (size / 2.0).max(1.0);
    let cols = (bbox.w / step).floor() as i64 + 1;
    let rows = (bbox.h / step).floor() as i64 + 1;
    const MAX_STAMPS: i64 = 40_000;
    if cols * rows > MAX_STAMPS {
        bail_invalid!("erase 的 region {}×{} 在 size {size} 下需要 {} 个盖章，超过上限 {MAX_STAMPS} ⇒ 把 data.size 调大（间距 = size/2 ⇒ 点数按 1/size² 下降）或分几次擦 ✓", bbox.w, bbox.h, cols * rows);
    }
    let mut out = Vec::with_capacity((cols * rows) as usize);
    for row in 0..rows {
        let y = bbox.y + row as f64 * step;
        for col in 0..cols {
            let col = if row % 2 == 0 { col } else { cols - 1 - col };
            out.push((bbox.x + col as f64 * step, y));
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StrokePressureProfile {
    /// 全程恒定 `pressure_max`。
    Constant,
    /// 双端 smoothstep 斜坡 + 中段满压（模拟真笔起收）。
    Simulate,
}

pub(super) struct StrokePathPlan {
    /// 每笔的点列：`[x, y, pressure, time_ms]`。
    pub(super) strokes: Vec<Vec<[f64; 4]>>,
    /// 总长为 0 被跳过的子路径数（计数进返回值报告，不静默）。
    pub(super) skipped_subpaths: usize,
    /// 全部成笔子路径的弧长合计。
    pub(super) length_total: f64,
}

pub(super) fn profile_smoothstep(tau: f64) -> f64 {
    let tau = tau.clamp(0.0, 1.0);
    tau * tau * (3.0 - 2.0 * tau)
}

pub(super) fn plan_stroke_path(
    subpaths: &[yanshi_render::path::Subpath],
    size: f64,
    profile: StrokePressureProfile,
    pressure_max: f64,
    ramp_ratio: f64,
    virtual_speed: f64,
) -> StrokePathPlan {
    use yanshi_render::path::{
        flatten_subpath, polyline_length, resample_by_arclength, FLATTEN_TOL,
    };
    let step = (0.20 * size).max(1.0);
    let mut plan = StrokePathPlan {
        strokes: Vec::new(),
        skipped_subpaths: 0,
        length_total: 0.0,
    };
    for sub in subpaths {
        let flat = flatten_subpath(sub, FLATTEN_TOL);
        let total = polyline_length(&flat);
        if total <= 0.0 {
            plan.skipped_subpaths += 1;
            continue;
        }
        let samples = resample_by_arclength(&flat, step);
        let points: Vec<[f64; 4]> = samples
            .iter()
            .map(|&(x, y, s)| {
                let u = s / total;
                let pressure = match profile {
                    StrokePressureProfile::Constant => pressure_max,
                    StrokePressureProfile::Simulate => {
                        if ramp_ratio <= 0.0 {
                            pressure_max
                        } else if u < ramp_ratio {
                            pressure_max * profile_smoothstep(u / ramp_ratio)
                        } else if u > 1.0 - ramp_ratio {
                            pressure_max * profile_smoothstep((1.0 - u) / ramp_ratio)
                        } else {
                            pressure_max
                        }
                    }
                };
                [x, y, pressure, (s / virtual_speed).round()]
            })
            .collect();
        plan.length_total += total;
        plan.strokes.push(points);
    }
    plan
}

pub(super) struct PathGuideSpec {
    polylines: Vec<Vec<(f64, f64)>>,
    radius: f64,
}

pub(super) fn resolve_path_guide(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Option<PathGuideSpec>> {
    let Some(guide) = args.get("path_guide") else {
        return Ok(None);
    };
    let invalid = |message: String| err_detail!(InvalidArgument, message);
    let Some(guide) = guide.as_object() else {
        return Err(invalid(
            "path_guide 必须是对象 {object_id|subpaths, snap_radius}".to_owned(),
        ));
    };
    let radius = guide
        .get("snap_radius")
        .and_then(Value::as_f64)
        .ok_or_else(|| invalid("path_guide.snap_radius 必填（吸附半径，像素）".to_owned()))?;
    if !radius.is_finite() || radius <= 0.0 {
        bail_invalid!("path_guide.snap_radius 必须 > 0，得到 {radius}");
    }
    let ref_id = guide.get("object_id").and_then(Value::as_str);
    let inline = guide.get("subpaths");
    let subpaths: Vec<yanshi_render::path::Subpath> = match (ref_id, inline) {
        (Some(_), Some(_)) => {
            return Err(invalid(
                "path_guide.object_id 与 path_guide.subpaths 只能给一个（二选一）".to_owned(),
            ));
        }
        (None, None) => {
            return Err(invalid(
                "path_guide 必须给 object_id（引用已有 path 形状）或 subpaths（内联路径）之一"
                    .to_owned(),
            ));
        }
        (Some(object_id), None) => {
            let state = document_state(ctx)?;
            let Some(object) = state.objects.get(object_id) else {
                bail_invalid!("path_guide.object_id 引用的对象不存在：{object_id}");
            };
            if object.deleted_by.is_some() {
                bail_invalid!("path_guide.object_id 引用的对象已被删除：{object_id}");
            }
            match yanshi_render::object::parse_object(object) {
                yanshi_render::object::Primitive::Shape {
                    kind: yanshi_render::object::ShapeKind::Path,
                    subpaths,
                    ..
                } => subpaths,
                _ => {
                    bail_invalid!("path_guide.object_id 引用的对象 {object_id} 不是 path 形状");
                }
            }
        }
        (None, Some(subpaths_value)) => {
            let wrapper = json!({ "subpaths": subpaths_value });
            match yanshi_render::object::parse_path_subpaths(&wrapper) {
                Ok(parsed) => parsed.subpaths,
                Err(reason) => {
                    return Err(invalid(format!("path_guide.subpaths 非法：{reason}")));
                }
            }
        }
    };
    let polylines: Vec<Vec<(f64, f64)>> = subpaths
        .iter()
        .map(|sub| yanshi_render::path::flatten_subpath(sub, yanshi_render::path::FLATTEN_TOL))
        .collect();
    Ok(Some(PathGuideSpec { polylines, radius }))
}

pub(super) fn apply_path_guide_xy(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    points: Vec<(f64, f64)>,
) -> Result<Vec<(f64, f64)>> {
    let Some(guide) = resolve_path_guide(ctx, args)? else {
        return Ok(points);
    };
    Ok(yanshi_render::path::snap_points_to_polylines(
        &points,
        &guide.polylines,
        guide.radius,
    ))
}

pub(super) fn write_stroke_path(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let invalid = |message: String| err_detail!(InvalidArgument, message);
    let ref_id = optional_str(args, "path_object_id");
    let inline = args.get("subpaths");
    let d_str = optional_str(args, "d");
    let source_count = usize::from(ref_id.is_some())
        + usize::from(inline.is_some())
        + usize::from(d_str.is_some());
    if source_count > 1 {
        return Err(invalid(
            "path_object_id / subpaths / d 只能给一个（三选一）".to_owned(),
        ));
    }
    if source_count == 0 {
        return Err(invalid(
            "必须给 path_object_id（引用已有 path 形状）、subpaths（内联路径）或 d（SVG 路径字符串）之一"
                .to_owned(),
        ));
    }
    let profile = match optional_str(args, "pressure_profile").as_deref() {
        None | Some("simulate_pressure") => StrokePressureProfile::Simulate,
        Some("constant") => StrokePressureProfile::Constant,
        Some(other) => {
            bail_invalid!("pressure_profile 只认 constant / simulate_pressure，得到 {other}");
        }
    };
    let pressure_max = args
        .get("pressure_max")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    if !(0.0..=1.0).contains(&pressure_max) {
        bail_invalid!("pressure_max 必须在 0..1，得到 {pressure_max}");
    }
    let ramp_ratio = args
        .get("ramp_ratio")
        .and_then(Value::as_f64)
        .unwrap_or(0.25);
    if !(0.0..=0.5).contains(&ramp_ratio) {
        bail_invalid!("ramp_ratio 必须在 0..0.5，得到 {ramp_ratio}");
    }
    let virtual_speed = args
        .get("virtual_speed")
        .and_then(Value::as_f64)
        .unwrap_or(0.5);
    if !virtual_speed.is_finite() || virtual_speed <= 0.0 {
        bail_invalid!("virtual_speed 必须 > 0，得到 {virtual_speed}");
    }
    let subpaths: Vec<yanshi_render::path::Subpath> = if let Some(d) = &d_str {
        let subpaths_json =
            parse_svg_d(d).map_err(|reason| invalid(format!("d 非法：{reason}")))?;
        let wrapper = json!({ "subpaths": subpaths_json });
        match yanshi_render::object::parse_path_subpaths(&wrapper) {
            Ok(parsed) => parsed.subpaths,
            Err(reason) => return Err(invalid(format!("d 非法：{reason}"))),
        }
    } else if let Some(object_id) = &ref_id {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id) else {
            bail_invalid!("找不到 path_object_id 引用的对象：{object_id}");
        };
        match yanshi_render::object::parse_object(object) {
            yanshi_render::object::Primitive::Shape {
                kind: yanshi_render::object::ShapeKind::Path,
                subpaths,
                ..
            } => subpaths,
            _ => {
                bail_invalid!(
                    "对象 {object_id} 不是 path 形状（需要 draw_shape 建的 kind=path 对象）"
                );
            }
        }
    } else {
        let wrapper = json!({ "subpaths": inline.cloned().unwrap_or(Value::Null) });
        match yanshi_render::object::parse_path_subpaths(&wrapper) {
            Ok(parsed) => parsed.subpaths,
            Err(reason) => return Err(invalid(format!("subpaths 非法：{reason}"))),
        }
    };
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(10.0);
    let plan = plan_stroke_path(
        &subpaths,
        size,
        profile,
        pressure_max,
        ramp_ratio,
        virtual_speed,
    );
    let mut base = args_object(args)?.clone();
    for key in [
        "path_object_id",
        "subpaths",
        "d",
        "pressure_profile",
        "pressure_max",
        "ramp_ratio",
        "virtual_speed",
    ] {
        base.remove(key);
    }
    base.insert("humanize".to_owned(), json!(false));
    let mut points_total = 0usize;
    for stroke in &plan.strokes {
        let mut stroke_args = base.clone();
        stroke_args.insert("points".to_owned(), json!(stroke));
        write_brush_stroke(ctx, &Value::Object(stroke_args))?;
        points_total += stroke.len();
    }
    Ok(json!({
        "ok": true,
        "strokes": plan.strokes.len(),
        "points_total": points_total,
        "skipped_subpaths": plan.skipped_subpaths,
        "length_total": plan.length_total,
    }))
}

pub(super) const OBJECT_PATCH_KEYS: [&str; 7] = [
    "visible", "enabled", "locked", "z_index", "layer_id", "metadata", "type",
];

pub(super) fn write_replace_object_data(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let data = require_object(args, "data")?.clone();
    if !data.is_object() {
        return Err(err_detail!(InvalidArgument, "data 必须是对象"));
    }
    let mut payload = json!({"object_id": object_id, "data": data});
    if let Some(declared) = optional_str(args, "type") {
        payload["type"] = json!(declared);
    }
    let result = ctx.commit(AtomKind::Supersede, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_update_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let patch = require_object(args, "patch")?.clone();
    let patch = patch.as_object().ok_or_else(|| missing("patch"))?;
    let mut atoms = Vec::new();
    for key in OBJECT_PATCH_KEYS {
        if let Some(value) = patch.get(key) {
            atoms.push(Atom::new(
                AtomKind::SetProperty,
                ctx.actor.clone(),
                ctx.session.clone(),
                json!({"object_id": object_id, "key": key, "value": value}),
            ));
        }
    }
    if atoms.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            "patch 中没有可修改的对象属性；改笔用 update_stroke"
        ));
    }
    let changeset = Changeset::new_id();
    let results = ctx.commit_changeset(atoms, changeset.clone())?;
    let responses: Vec<Value> = results
        .iter()
        .map(|result| commit_response(result, None, None, Vec::new()))
        .collect();
    Ok(json!({
        "changeset_id": changeset,
        "atoms": responses,
        "count": results.len(),
        "head": results.last().map(|result| result.head_seq),
    }))
}

pub(super) fn ensure_stroke_restylable(kind: ObjectType, object_id: &str) -> Result<()> {
    let otherwise = match kind {
        ObjectType::Stroke | ObjectType::Path => return Ok(()),
        ObjectType::RasterPatch => {
            "是 raster_patch，而且**它没有留下来源参数**（不是用画笔画的 ⇒ 例如导入的图 / 介质笔触 / 渐变）\
             ⇒ 颜色已经烘进像素，无法反推它是怎么画出来的。要换色请**撤销后用想要的颜色重画一笔**"
        }
        ObjectType::Shape => "是 shape：颜色请用 replace_object_data 改 data.color",
        ObjectType::Text => "是 text：内容与颜色请用 replace_object_data 改 data",
        ObjectType::Group => "是 group：组自己不出像素 ⇒ 请改**成员对象**",
        ObjectType::Instance => {
            "是 instance：画面来自 master ⇒ 请改 **master**，或先 detach_instance"
        }
        ObjectType::Adjustment => "是 adjustment：参数在 data.params ⇒ 请用 update_adjustment",
        ObjectType::Filter => "是 filter：参数在 data.params ⇒ 请用 update_filter",
        ObjectType::Retouch | ObjectType::Liquify => {
            "是修图对象（retouch / liquify）：没有可改的笔迹数据 ⇒ 请用对应工具重做"
        }
    };
    Err(err_detail!(
        InvalidArgument,
        format!("update_stroke 只作用于笔迹（stroke）与路径（path）；对象 {object_id} {otherwise}")
    )
    .with_object(object_id.to_owned()))
}

pub(super) fn restyle_baked_brush_stroke(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    object_id: &str,
    layer_id: &str,
    data: &Value,
) -> Result<Value> {
    let refuse =
        |why: String| Err(err_detail!(InvalidArgument, why).with_object(object_id.to_owned()));
    let Some(source) = data.get("source") else {
        return refuse(format!(
            "对象 {object_id} 是光栅补丁，且**没有留下来源参数** ⇒ 颜色已经烘进像素、无法反推画法 ✓；             要换色请**撤销后用想要的颜色重画一笔** ✓"
        ));
    };
    let kind = source.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind != "brush" {
        let what = if kind.is_empty() { "未知" } else { kind };
        return refuse(format!(
            "对象 {object_id} 的来源是「{what}」⇒ 这一步只支持**画笔（brush）**画的笔触 ✓；             它的颜色请用它自己的工具重画 ✓（例如 medium_stroke 的 color ✓）"
        ));
    }
    let core = args.get("core").and_then(Value::as_object);
    if let Some(core) = core {
        for key in core.keys() {
            if key != "color"
                && key != "color_to"
                && key != "color_space"
                && key != "size"
                && key != "opacity"
                && key != "hardness"
            {
                return refuse(format!(
                    "画笔笔触的重跑只认 color / color_to / color_space / size / opacity / hardness ✓（收到 {key} ✗）——                      其它项（点列 / 混合模式…）请撤销后重画一笔 ✓"
                ));
            }
        }
    }
    let brush = source
        .get("brush")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("对象 {object_id} 的来源里没有 brush")
            )
        })?
        .to_owned();
    let size = core
        .and_then(|core| core.get("size"))
        .and_then(Value::as_f64)
        .or_else(|| source.get("size").and_then(Value::as_f64));
    let color_to = core
        .and_then(|core| core.get("color_to"))
        .cloned()
        .or_else(|| source.get("color_to").cloned())
        .filter(|value| !value.is_null());
    let opacity = core
        .and_then(|core| core.get("opacity"))
        .and_then(Value::as_f64)
        .or_else(|| source.get("opacity").and_then(Value::as_f64));
    let hardness = core
        .and_then(|core| core.get("hardness"))
        .and_then(Value::as_f64)
        .or_else(|| source.get("hardness").and_then(Value::as_f64));
    let color = core
        .and_then(|core| core.get("color"))
        .cloned()
        .or_else(|| source.get("color").cloned())
        .filter(|value| !value.is_null());
    let (_, probe) = load_brush(ctx.workspace, &brush)?;
    if brush_reads_the_canvas(&probe) {
        return refuse(format!(
            "笔刷「{brush}」会**读画布**（涂抹 / colorize 一类 ✓）⇒ 它的结果取决于**底下当时是什么** ✓；             而现在底下已经有这一笔了 ✗ ⇒ 重跑会把它自己再抹一遍 ✓。             要换色请**撤销后用新颜色重画一笔** ✓"
        ));
    }
    let explicit_space = match core.and_then(|core| core.get("color_space")) {
        Some(value) => color_space_from_value(Some(value))?,
        None => None,
    };
    let mut merged_source = source.clone();
    merged_source["color"] = color.clone().unwrap_or(Value::Null);
    merged_source["color_to"] = color_to.clone().unwrap_or(Value::Null);
    merged_source["size"] = size.map(|value| json!(value)).unwrap_or(Value::Null);
    merged_source["opacity"] = opacity.map(|value| json!(value)).unwrap_or(Value::Null);
    merged_source["hardness"] = hardness.map(|value| json!(value)).unwrap_or(Value::Null);
    merged_source["color_space"] = match explicit_space {
        Some(yanshi_render::color::ColorSpace::Srgb) => json!("srgb"),
        Some(yanshi_render::color::ColorSpace::Linear) => json!("linear"),
        None => source.get("color_space").cloned().unwrap_or(Value::Null),
    };
    let paint = replay_brush_paint(ctx, &merged_source)?;
    let hash = ctx.workspace.store().put(&paint.rgba)?;
    let mut new_data = data.clone();
    new_data["bitmap"] = json!({
        "blob_hash": hash.to_string(),
        "size": paint.rgba.len(),
        "mime_type": "image/x-yanshi-raw",
    });
    new_data["region"] = json!({"x": paint.x0, "y": paint.y0, "w": paint.width, "h": paint.height});
    new_data["width"] = json!(paint.width);
    new_data["height"] = json!(paint.height);
    if let Some(value) = color.as_ref() {
        new_data["color"] = value.clone();
    }
    if let Some(value) = size {
        new_data["size"] = json!(value);
    }
    new_data["source"] = merged_source;
    if let Some(value) = opacity {
        new_data["opacity"] = json!(value);
    }
    if let Some(value) = hardness {
        new_data["hardness"] = json!(value);
    }
    let payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": new_data,
    });
    let result = ctx.commit(AtomKind::Supersede, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_update_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    if let Some(core) = args.get("core").and_then(Value::as_object) {
        let _ = color_space_from_value(core.get("color_space"))?;
    }
    let state = document_state(ctx)?;
    let object = state.objects.get(&object_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
            .with_object(object_id.clone())
    })?;
    if object.object_type == ObjectType::RasterPatch {
        let layer_id = object.layer_id.clone();
        let data = object.data.clone();
        return restyle_baked_brush_stroke(ctx, args, &object_id, &layer_id, &data);
    }
    ensure_stroke_restylable(object.object_type, &object_id)?;
    let mut data = object.data.clone();
    if !data.is_object() {
        data = json!({});
    }
    if let Some(core) = args.get("core").and_then(Value::as_object) {
        for (key, value) in core {
            data[key] = value.clone();
        }
    }
    if let Some(preset) = optional_str(args, "preset") {
        data["preset"] = json!(preset);
    }
    if let Some(advanced) = args.get("advanced") {
        data["advanced"] = advanced.clone();
    }
    if args.get("core").is_none() && args.get("preset").is_none() && args.get("advanced").is_none()
    {
        return Err(err_detail!(
            InvalidArgument,
            "update_stroke 需要 core / preset / advanced 至少一项"
        ));
    }
    validate_colors(&data)?;
    let layer_id = object.layer_id.clone();
    let payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": data,
    });
    let result = ctx.commit(AtomKind::Supersede, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn group_members(ctx: &mut ToolContext<'_>, group_id: &str) -> Option<Vec<String>> {
    let state = document_state(ctx).ok()?;
    let object = state.objects.get(group_id)?;
    if object.object_type != yanshi_core::ObjectType::Group {
        return None;
    }
    Some(
        object
            .data
            .get("members")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
    )
}

pub(super) fn check_group_members(ctx: &mut ToolContext<'_>, group_id: &str) -> Result<()> {
    let state = document_state(ctx)?;
    if state.objects.get(group_id).map(|object| object.object_type)
        != Some(yanshi_core::ObjectType::Group)
    {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("组 {group_id} 不存在（或不是对象组）")
        ));
    }
    Ok(())
}
