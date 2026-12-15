//! 渐变铺底、纹理背景、底色与调色板工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_gradient_blend(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let brush = require_str(args, "brush")?;
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .ok_or_else(|| err_detail!(InvalidArgument, "size 必须是数字（像素）".to_string()))?;
    let steps = args
        .get("steps")
        .and_then(Value::as_f64)
        .unwrap_or(64.0)
        .clamp(2.0, 200.0) as usize;
    let smooth = args.get("smooth").and_then(Value::as_bool).unwrap_or(false);

    let point_of = |key: &str| -> Result<(f64, f64, Value)> {
        let value = args.get(key).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("缺少 {key}（应为 {{x, y, color}}）")
            )
        })?;
        let x = value
            .get("x")
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("{key}.x 不是数字")))?;
        let y = value
            .get("y")
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("{key}.y 不是数字")))?;
        let color = value
            .get("color")
            .cloned()
            .ok_or_else(|| err_detail!(InvalidArgument, format!("{key}.color 缺失")))?;
        Ok((x, y, color))
    };
    let (from_x, from_y, from_color) = point_of("from")?;
    let (to_x, to_y, to_color) = point_of("to")?;

    let rgba_of = |value: &Value, key: &str| -> Result<([f64; 3], f64)> {
        let rgba = yanshi_render::color::parse_spec_color(value).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                yanshi_render::color::color_error(value)
                    .unwrap_or_else(|| format!("{key} 颜色格式非法"))
            )
        })?;
        Ok((
            [
                f64::from(yanshi_render::color::linear_to_byte_exact(rgba[0])),
                f64::from(yanshi_render::color::linear_to_byte_exact(rgba[1])),
                f64::from(yanshi_render::color::linear_to_byte_exact(rgba[2])),
            ],
            f64::from((rgba[3].clamp(0.0, 1.0) * 255.0).round()),
        ))
    };
    let (from_rgb, from_alpha) = rgba_of(&from_color, "from")?;
    let (to_rgb, to_alpha) = rgba_of(&to_color, "to")?;

    let span = ((to_x - from_x).powi(2) + (to_y - from_y).powi(2)).sqrt();
    let (unit_x, unit_y) = if span > 1e-9 {
        ((to_x - from_x) / span, (to_y - from_y) / span)
    } else {
        (1.0, 0.0)
    };
    let gap = (size * 1.5).max(4.0);

    let mut object_ids: Vec<Value> = Vec::new();
    let mut first_stroke = Value::Null;
    let (mut first_color, mut last_color) = (String::new(), String::new());
    for index in 0..steps {
        ctx.check_cancelled()?;
        let t = index as f64 / (steps - 1) as f64;
        let x = from_x + (to_x - from_x) * t;
        let y = from_y + (to_y - from_y) * t;
        let mix = |a: f64, b: f64| (a + (b - a) * t).round().clamp(0.0, 255.0);
        let (r, g, b) = (
            mix(from_rgb[0], to_rgb[0]),
            mix(from_rgb[1], to_rgb[1]),
            mix(from_rgb[2], to_rgb[2]),
        );
        let a = mix(from_alpha, to_alpha);
        let hex = format!("#{:02x}{:02x}{:02x}", r as u8, g as u8, b as u8);
        if index == 0 {
            first_color = hex.clone();
        }
        if index + 1 == steps {
            last_color = hex.clone();
        }
        let stroke = json!({
            "layer_id": layer_id,
            "brush": brush,
            "points": [
                [x.round(), y.round(), 0.5],
                [(x + unit_x * gap).round(), (y + unit_y * gap).round(), 0.5],
            ],
            "size": size.round() as i64,
            "color": {"r": r, "g": g, "b": b, "a": a},
            "smooth": smooth,
        });
        if first_stroke.is_null() {
            first_stroke = stroke.clone();
        }
        let result = write_brush_stroke(ctx, &stroke)?;
        if let Some(id) = result.get("object_id") {
            object_ids.push(id.clone());
        }
    }
    Ok(json!({
        "ok": true,
        "strokes": steps,
        "first_stroke": first_stroke,
        "first_color": first_color,
        "last_color": last_color,
        "object_ids": object_ids,
    }))
}

pub(super) fn write_gradient_fill(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let from = parse_color_arg(args.get("from"), "from")?;
    let to = parse_color_arg(args.get("to"), "to")?;
    let kind = optional_str(args, "kind").unwrap_or_else(|| "linear".to_string());
    if !matches!(kind.as_str(), "linear" | "radial") {
        bail_invalid!("未知渐变类型 {kind} ⇒ 可用：linear / radial");
    }
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("找不到文档 {}", ctx.doc_id)))?;
    let (target_x, target_y, width, height) = match args.get("region") {
        Some(value) => {
            let parsed = parse_bbox(value)?;
            let x = (parsed.x.max(0.0) as i32).min(canvas_width as i32);
            let y = (parsed.y.max(0.0) as i32).min(canvas_height as i32);
            let w = (parsed.w.max(1.0) as i32)
                .min(canvas_width as i32 - x)
                .max(1) as usize;
            let h = (parsed.h.max(1.0) as i32)
                .min(canvas_height as i32 - y)
                .max(1) as usize;
            (x, y, w, h)
        }
        None => (0, 0, canvas_width as usize, canvas_height as usize),
    };
    if width == 0 || height == 0 {
        return Err(err_detail!(PreconditionFailed, "文档尺寸是 0 ⇒ 填不了渐变"));
    }

    let angle_degrees = args.get("angle").and_then(Value::as_f64).unwrap_or(0.0);
    let angle_radians = angle_degrees.to_radians();
    let direction = (angle_radians.cos(), angle_radians.sin());
    let corners = [
        (0.0, 0.0),
        (width as f64, 0.0),
        (0.0, height as f64),
        (width as f64, height as f64),
    ];
    let projections: Vec<f64> = corners
        .iter()
        .map(|(x, y)| x * direction.0 + y * direction.1)
        .collect();
    let min_projection = projections.iter().cloned().fold(f64::MAX, f64::min);
    let max_projection = projections.iter().cloned().fold(f64::MIN, f64::max);
    let span = (max_projection - min_projection).max(1e-6);

    let center = match args.get("center") {
        Some(value) => {
            let x = value.get("x").and_then(Value::as_f64).or_else(|| {
                value
                    .as_array()
                    .and_then(|items| items.first())
                    .and_then(Value::as_f64)
            });
            let y = value.get("y").and_then(Value::as_f64).or_else(|| {
                value
                    .as_array()
                    .and_then(|items| items.get(1))
                    .and_then(Value::as_f64)
            });
            match (x, y) {
                (Some(x), Some(y)) => (x - target_x as f64, y - target_y as f64),
                _ => return Err(err_detail!(InvalidArgument, "center 必须是 {x,y} 或 [x,y]")),
            }
        }
        None => (width as f64 / 2.0, height as f64 / 2.0),
    };
    let radius = args
        .get("radius")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| ((width as f64).powi(2) + (height as f64).powi(2)).sqrt() / 2.0)
        .max(1e-6);

    let mut rgba = vec![0u8; width * height * 4];
    for row in 0..height {
        for column in 0..width {
            let t = if kind == "radial" {
                let dx = column as f64 - center.0;
                let dy = row as f64 - center.1;
                ((dx * dx + dy * dy).sqrt() / radius).clamp(0.0, 1.0)
            } else {
                let projection = column as f64 * direction.0 + row as f64 * direction.1;
                ((projection - min_projection) / span).clamp(0.0, 1.0)
            };
            let at = (row * width + column) * 4;
            for channel in 0..4 {
                let a = from[channel] as f64;
                let b = to[channel] as f64;
                rgba[at + channel] = (a + (b - a) * t).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let composite = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "layer_id": layer_id,
        "object_id": optional_str(args, "object_id"),
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": target_x, "y": target_y, "w": width, "h": height},
    });
    let mut value = write_import_image(ctx, &import_args)?;
    value["kind"] = json!(kind);
    value["angle"] = json!(angle_degrees);
    value["region"] = json!({"x": target_x, "y": target_y, "w": width, "h": height});
    Ok(value)
}

fn parse_hex_colour(text: &str) -> Option<[u8; 4]> {
    let trimmed = text.trim();
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let digits: Vec<u8> = body
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<Vec<u8>>>()?;
    match digits.len() {
        3 => Some([digits[0] * 17, digits[1] * 17, digits[2] * 17, 255]),
        4 => Some([
            digits[0] * 17,
            digits[1] * 17,
            digits[2] * 17,
            digits[3] * 17,
        ]),
        6 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            255,
        ]),
        8 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            digits[6] * 16 + digits[7],
        ]),
        _ => None,
    }
}

pub(super) fn parse_colour_value(value: &Value, name: &str) -> Result<[u8; 4]> {
    if let Some(text) = value.as_str() {
        return parse_hex_colour(text).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("{name} 的颜色 {text:?} 解析不了 ⇒ 给 #rgb / #rrggbb / #rrggbbaa 或 {{r,g,b,a}}（0..255）或 {{h,s,l}}（h 用度，s/l 用 0..1）"))
        });
    }
    let object = value.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, format!("{name} 必须是颜色对象 {{r,g,b,a}}（0..255）/ {{h,s,l}}（h 用度，s/l 用 0..1）或 #rrggbb 这样的字符串"))
    })?;
    if object.contains_key("h") && !object.contains_key("r") {
        let h = object.get("h").and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("{name} 的 h 必须是数字（度，0..360）")
            )
        })?;
        let frac = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_f64)
                .map(|v| if v > 1.0 { v / 100.0 } else { v })
                .unwrap_or(0.0)
        };
        let [r, g, b] = yanshi_render::color::hsl_to_srgb(h, frac("s"), frac("l"));
        let a = object
            .get("a")
            .and_then(Value::as_u64)
            .unwrap_or(255)
            .min(255) as u8;
        return Ok([r, g, b, a]);
    }
    let mut out = [0u8; 4];
    for (index, key) in ["r", "g", "b", "a"].iter().enumerate() {
        let raw = object.get(*key).and_then(Value::as_u64);
        let fallback = if *key == "a" { 255 } else { 0 };
        out[index] = raw.unwrap_or(fallback).min(255) as u8;
    }
    Ok(out)
}

pub(super) fn parse_color_arg(value: Option<&Value>, name: &str) -> Result<[u8; 4]> {
    let value = value.ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            format!("{name} 缺失 ⇒ 给 #rrggbb 或 {{r,g,b,a}}")
        )
    })?;
    parse_colour_value(value, name)
}

pub(super) fn write_texture_background(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let texture = require_str(args, "texture")?;
    let mode = optional_str(args, "mode").unwrap_or_else(|| "tile".to_string());
    if !matches!(mode.as_str(), "tile" | "stretch" | "cover") {
        bail_invalid!("未知铺法 {mode} ⇒ 可用：tile / stretch / cover");
    }
    let region = match args.get("region") {
        Some(value) => {
            let parsed = parse_bbox(value)?;
            Some((
                parsed.x.max(0.0) as i32,
                parsed.y.max(0.0) as i32,
                parsed.w.max(1.0) as i32,
                parsed.h.max(1.0) as i32,
            ))
        }
        None => None,
    };
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("找不到文档 {}", ctx.doc_id)))?;
    let (target_x, target_y, width, height) = match region {
        Some((rx, ry, rw, rh)) => {
            let x = rx.min(canvas_width as i32).max(0);
            let y = ry.min(canvas_height as i32).max(0);
            let w = rw.min(canvas_width as i32 - x).max(1) as usize;
            let h = rh.min(canvas_height as i32 - y).max(1) as usize;
            (x, y, w, h)
        }
        None => (0, 0, canvas_width as usize, canvas_height as usize),
    };
    if width == 0 || height == 0 || canvas_width == 0 || canvas_height == 0 {
        return Err(err_detail!(PreconditionFailed, "文档尺寸是 0 ⇒ 铺不了背景"));
    }

    let path = ctx.workspace.resolve_asset("texture", &texture)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到纹理 {}：{error}", path.display())
        )
    })?;
    let Some((tile_width, tile_height, tile_rgba)) = yanshi_render::png::decode_png(&bytes) else {
        bail_invalid!(
            "{} 不是能解码的 PNG ⇒ 本项目只解 8 位、非隔行的 RGB/RGBA ✓",
            path.display()
        );
    };
    let (tile_width, tile_height) = (tile_width as usize, tile_height as usize);
    if tile_width == 0 || tile_height == 0 {
        bail_invalid!("{} 的尺寸是 0", path.display());
    }

    let mut rgba = vec![0u8; width * height * 4];
    match mode.as_str() {
        "stretch" => {
            rgba = yanshi_core::resample::resample_rgba(
                &tile_rgba,
                tile_width as u32,
                tile_height as u32,
                width as u32,
                height as u32,
                yanshi_core::resample::ResampleFilter::Bilinear,
            )
            .ok_or_else(|| err_detail!(PreconditionFailed, "把纹理拉伸到画布尺寸时重采样失败"))?;
        }
        "cover" => {
            let scale = (width as f64 / tile_width as f64).max(height as f64 / tile_height as f64);
            let scaled_width = ((tile_width as f64 * scale).round() as usize).max(1);
            let scaled_height = ((tile_height as f64 * scale).round() as usize).max(1);
            let scaled = yanshi_core::resample::resample_rgba(
                &tile_rgba,
                tile_width as u32,
                tile_height as u32,
                scaled_width as u32,
                scaled_height as u32,
                yanshi_core::resample::ResampleFilter::Bilinear,
            )
            .ok_or_else(|| err_detail!(PreconditionFailed, "把纹理等比放大时重采样失败"))?;
            let offset_x = (scaled_width.saturating_sub(width)) / 2;
            let offset_y = (scaled_height.saturating_sub(height)) / 2;
            for row in 0..height {
                for column in 0..width {
                    let source_x = (offset_x + column).min(scaled_width - 1);
                    let source_y = (offset_y + row).min(scaled_height - 1);
                    let from = (source_y * scaled_width + source_x) * 4;
                    let to = (row * width + column) * 4;
                    rgba[to..to + 4].copy_from_slice(&scaled[from..from + 4]);
                }
            }
        }
        _ => {
            for row in 0..height {
                for column in 0..width {
                    let document_x = target_x as usize + column;
                    let document_y = target_y as usize + row;
                    let source_x = document_x % tile_width;
                    let source_y = document_y % tile_height;
                    let from = (source_y * tile_width + source_x) * 4;
                    let to = (row * width + column) * 4;
                    rgba[to..to + 4].copy_from_slice(&tile_rgba[from..from + 4]);
                }
            }
        }
    }

    let mut created_layer: Option<String> = None;
    let layer_id = match optional_str(args, "layer_id") {
        Some(given) => given,
        None => {
            let made = write_create_layer(ctx, &json!({ "name": "背景（纹理）" }))?;
            let new_id = made
                .get("layer_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    err_detail!(
                        PreconditionFailed,
                        format!("建背景图层之后没拿到 layer_id：{made}")
                    )
                })?
                .to_string();
            created_layer = Some(new_id.clone());
            let listed = read_list_layers(ctx)?;
            let mut order: Vec<String> = vec![new_id.clone()];
            if let Some(items) = listed.get("layers").and_then(Value::as_array) {
                for item in items {
                    if let Some(id) = item.get("layer_id").and_then(Value::as_str) {
                        if id != new_id {
                            order.push(id.to_string());
                        }
                    }
                }
            }
            if region.is_none() {
                write_reorder_layers(ctx, &json!({ "order": order }))?;
            }
            new_id
        }
    };

    let composite = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "layer_id": layer_id,
        "object_id": optional_str(args, "object_id"),
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": target_x, "y": target_y, "w": width, "h": height},
    });
    let layer_had_content = {
        let listed = read_list_layers(ctx)?;
        listed
            .get("layers")
            .and_then(Value::as_array)
            .and_then(|layers| {
                layers.iter().find(|layer| {
                    layer.get("layer_id").and_then(Value::as_str) == Some(layer_id.as_str())
                })
            })
            .and_then(|layer| layer.get("objects").and_then(Value::as_u64))
            .map(|count| count > 0)
            .unwrap_or(false)
    };
    let mut value = write_import_image(ctx, &import_args)?;
    value["texture"] = json!(texture);
    value["mode"] = json!(mode);
    if created_layer.is_none() && layer_had_content {
        value["warning"] = json!(
            "指定的图层里本来就有对象 ⇒ 实测**同层内后导入的位图会压在已有对象之上** \
             ⇒ 想让纹理当背景，请**让它单独占一层**（不传 layer_id 就会自建一层并沉到最底）"
        );
    }
    value["region"] = json!({"x": target_x, "y": target_y, "w": width, "h": height});
    value["is_patch"] = json!(region.is_some());
    value["tile_size"] = json!({"width": tile_width, "height": tile_height});
    if let Some(layer) = created_layer {
        value["created_layer"] = json!(layer);
    }
    Ok(value)
}

const TONED_GROUND_LAYER_NAME: &str = "底色（笔触）";

fn toned_ground_next(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) as f64 / u64::MAX as f64
}

fn toned_ground_channel(color: &Value, key: &str, required: bool) -> Result<u8> {
    match color.get(key) {
        None => {
            if required {
                Err(err_detail!(InvalidArgument, format!("toned_ground 的 color 缺少 {key} ⇒ 给完整的 {{r,g,b,a}}（0..255 整数；a 可缺省为 255）")))
            } else {
                Ok(255)
            }
        }
        Some(value) => {
            let number = value.as_i64().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("toned_ground 的 color.{key} 必须是 0..255 的整数（给了 {value}）⇒ 小数、字符串、负数、超 255 都不收"))
            })?;
            if !(0..=255).contains(&number) {
                bail_invalid!(
                    "toned_ground 的 color.{key} 越界（{number}）⇒ 只收 0..255，不静默夹紧"
                );
            }
            Ok(number as u8)
        }
    }
}

pub(super) fn write_toned_ground(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let color_value = args.get("color").ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "toned_ground 必须给 color（{r,g,b,a}，0..255 整数）⇒ 不给颜色不会静默铺底".to_string()
        )
    })?;
    if !color_value.is_object() {
        bail_invalid!("toned_ground 的 color 必须是对象 {{r,g,b,a}}（给了 {color_value}）");
    }
    let r = toned_ground_channel(color_value, "r", true)?;
    let g = toned_ground_channel(color_value, "g", true)?;
    let b = toned_ground_channel(color_value, "b", true)?;
    let a = toned_ground_channel(color_value, "a", false)?;
    let strength = match args.get("strength") {
        None => 0.5,
        Some(value) => {
            let number = value.as_f64().ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    format!("toned_ground 的 strength 必须是数字（给了 {value}）")
                )
            })?;
            if !number.is_finite() || !(0.0..=1.0).contains(&number) {
                bail_invalid!(
                    "toned_ground 的 strength 必须在 0..1（给了 {number}）⇒ 越界不再静默夹紧"
                );
            }
            number
        }
    };
    let seed = match args.get("seed") {
        None => 42,
        Some(value) => value.as_u64().ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("toned_ground 的 seed 必须是非负整数（给了 {value}）")
            )
        })?,
    };
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("找不到文档 {}", ctx.doc_id)))?;
    if canvas_width == 0 || canvas_height == 0 {
        return Err(err_detail!(
            PreconditionFailed,
            "文档尺寸是 0 ⇒ 铺不了底色".to_string()
        ));
    }
    let listed = read_list_layers(ctx)?;
    let mut replaced = false;
    if let Some(layers) = listed.get("layers").and_then(Value::as_array) {
        let old: Vec<String> = layers
            .iter()
            .filter(|layer| {
                layer.get("name").and_then(Value::as_str) == Some(TONED_GROUND_LAYER_NAME)
            })
            .filter_map(|layer| {
                layer
                    .get("layer_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        for layer_id in old {
            write_delete_layer(ctx, &json!({ "layer_id": layer_id }))?;
            replaced = true;
        }
    }
    let made = write_create_layer(ctx, &json!({ "name": TONED_GROUND_LAYER_NAME }))?;
    let layer_id = made
        .get("layer_id")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(
                PreconditionFailed,
                format!("建底色图层之后没拿到 layer_id：{made}")
            )
        })?
        .to_string();
    let listed = read_list_layers(ctx)?;
    let mut order: Vec<String> = vec![layer_id.clone()];
    if let Some(items) = listed.get("layers").and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.get("layer_id").and_then(Value::as_str) {
                if id != layer_id {
                    order.push(id.to_string());
                }
            }
        }
    }
    write_reorder_layers(ctx, &json!({ "order": order }))?;
    let min_side = (canvas_width as f64).min(canvas_height as f64);
    let size = (min_side / 6.0).clamp(16.0, 256.0);
    let step = size * 0.30;
    let half = size * 0.25;
    let mut rows: Vec<f64> = Vec::new();
    let mut row_y = size * 0.2;
    while row_y - half < canvas_height as f64 {
        rows.push(row_y);
        row_y += step;
    }
    let mut rng = seed;
    let mut deltas: Vec<[f64; 3]> = rows
        .iter()
        .map(|_| {
            let amp = strength * 32.0;
            [
                (toned_ground_next(&mut rng) * 2.0 - 1.0) * amp,
                (toned_ground_next(&mut rng) * 2.0 - 1.0) * amp,
                (toned_ground_next(&mut rng) * 2.0 - 1.0) * amp,
            ]
        })
        .collect();
    if !deltas.is_empty() {
        let count = deltas.len() as f64;
        for channel in 0..3 {
            let mean = deltas.iter().map(|delta| delta[channel]).sum::<f64>() / count;
            for delta in deltas.iter_mut() {
                delta[channel] -= mean;
            }
        }
    }
    let base = [f64::from(r), f64::from(g), f64::from(b)];
    let mut strokes = 0usize;
    for (index, y) in rows.iter().enumerate() {
        ctx.check_cancelled()?;
        let delta = deltas[index];
        let row_color = json!({
            "r": (base[0] + delta[0]).round().clamp(0.0, 255.0),
            "g": (base[1] + delta[1]).round().clamp(0.0, 255.0),
            "b": (base[2] + delta[2]).round().clamp(0.0, 255.0),
            "a": f64::from(a),
        });
        let point_step = (size * 0.5).max(12.0);
        let mut points: Vec<Value> = Vec::new();
        let mut x = -size / 2.0;
        while x <= canvas_width as f64 + size / 2.0 {
            let jitter = (toned_ground_next(&mut rng) * 2.0 - 1.0) * size * 0.15;
            let pressure = 0.75 + 0.25 * toned_ground_next(&mut rng);
            points.push(json!([
                x.round(),
                (y + jitter).round(),
                (pressure * 100.0).round() / 100.0,
            ]));
            x += point_step;
        }
        write_brush_stroke(
            ctx,
            &json!({
                "layer_id": layer_id,
                "brush": "Classic_Paint",
                "points": points,
                "size": size.round() as i64,
                "color": row_color,
                "label": "toned_ground",
            }),
        )?;
        strokes += 1;
    }
    Ok(json!({
        "ok": true,
        "layer_id": layer_id,
        "created_layer": layer_id,
        "replaced": replaced,
        "brush": "Classic_Paint",
        "color": {"r": r, "g": g, "b": b, "a": a},
        "strength": strength,
        "seed": seed,
        "strokes": strokes,
        "region": {"x": 0, "y": 0, "w": canvas_width, "h": canvas_height},
        "execution": execution_report(ctx),
    }))
}

fn rebackground_channel(color: &Value, key: &str, required: bool) -> Result<u8> {
    match color.get(key) {
        None => {
            if required {
                Err(err_detail!(InvalidArgument, format!("rebackground 的 color 缺少 {key} ⇒ 给完整的 {{r,g,b,a}}（0..255 整数；a 可缺省为 255）")))
            } else {
                Ok(255)
            }
        }
        Some(value) => {
            let number = value.as_i64().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("rebackground 的 color.{key} 必须是 0..255 的整数（给了 {value}）⇒ 小数、字符串、负数、超 255 都不收"))
            })?;
            if !(0..=255).contains(&number) {
                bail_invalid!(
                    "rebackground 的 color.{key} 越界（{number}）⇒ 只收 0..255，不静默夹紧"
                );
            }
            Ok(number as u8)
        }
    }
}

pub(super) fn write_rebackground(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let previous_background = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(
                ReferenceNotFound,
                format!(
                    "文档 {} 未打开 ⇒ 先建文档或打开已有文档，再改底色",
                    ctx.doc_id
                )
            )
        })?;
        document.state().background.clone()
    };
    let color_value = args.get("color").ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "rebackground 必须给 color（{r,g,b,a}，0..255 整数）⇒ 不给颜色不会静默改底".to_string()
        )
    })?;
    if !color_value.is_object() {
        bail_invalid!("rebackground 的 color 必须是对象 {{r,g,b,a}}（给了 {color_value}）");
    }
    let r = rebackground_channel(color_value, "r", true)?;
    let g = rebackground_channel(color_value, "g", true)?;
    let b = rebackground_channel(color_value, "b", true)?;
    let a = rebackground_channel(color_value, "a", false)?;
    let background = json!({"r": r, "g": g, "b": b, "a": a});
    let result = ctx.commit(AtomKind::SetBackground, json!({"background": background}))?;
    let mut value = finish_mutation(ctx, &result, None)?;
    value["previous_background"] = previous_background;
    value["background"] = background;
    Ok(value)
}

pub(super) fn write_save_palette(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = require_str(args, "name")?;
    let colors = require_array(args, "colors")?;
    if colors.is_empty() {
        return Err(err_detail!(InvalidArgument, "colors 不能为空".to_string()));
    }
    let channel = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64);
    let mut lines = String::from("GIMP Palette\nName: yanshi\nColumns: 0\n#\n");
    for (index, color) in colors.iter().enumerate() {
        let (r, g, b) = if let (Some(r), Some(g), Some(b)) = (
            channel(color, "r"),
            channel(color, "g"),
            channel(color, "b"),
        ) {
            (r, g, b)
        } else if let Some(text) = color.as_str() {
            let hex = text.trim_start_matches('#');
            if hex.len() != 6 {
                bail_invalid!("第 {index} 项既不是 {{r,g,b}} 也不是 #rrggbb：{text}");
            }
            let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16);
            match (parse(0..2), parse(2..4), parse(4..6)) {
                (Ok(r), Ok(g), Ok(b)) => (f64::from(r), f64::from(g), f64::from(b)),
                _ => {
                    return Err(err_detail!(
                        InvalidArgument,
                        format!("第 {index} 项的十六进制读不出来：{text}")
                    ))
                }
            }
        } else {
            bail_invalid!("第 {index} 项既不是 {{r,g,b}} 也不是 #rrggbb");
        };
        lines.push_str(&format!(
            "{:3} {:3} {:3}\tcolor{}\n",
            r.round().clamp(0.0, 255.0) as u8,
            g.round().clamp(0.0, 255.0) as u8,
            b.round().clamp(0.0, 255.0) as u8,
            index + 1
        ));
    }
    let imported = write_import_asset(
        ctx,
        &json!({
            "kind": "palette",
            "name": name,
            "data_base64": crate::base64::encode(lines.as_bytes()),
            "overwrite": true,
        }),
    )?;
    let listed = write_list_palette_colors(ctx, &json!({"palette": name, "limit": 0}))?;
    Ok(json!({
        "ok": true,
        "name": name,
        "saved": colors.len(),
        "imported": imported,
        "colors": listed.get("colors").cloned().unwrap_or(Value::Null),
    }))
}

pub(super) fn write_list_palette_colors(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let palette = require_str(args, "palette")?;
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(512) as usize;
    let all = ctx.workspace.palette_colors(&palette)?;
    let total = all.len();
    let take = if limit == 0 { total } else { limit.min(total) };
    let colors: Vec<Value> = all
        .iter()
        .take(take)
        .map(|color| {
            json!({
                "r": color.r, "g": color.g, "b": color.b,
                "hex": format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b),
                "name": color.name,
            })
        })
        .collect();
    Ok(json!({
        "palette": palette,
        "count": colors.len(),
        "total": total,
        "truncated": take < total,
        "hint": if take < total {
            "只返回了前一部分 ⇒ 传 limit: 0 或更大的数可拿到全部"
        } else {
            "这是这个调色板的全部颜色"
        },
        "colors": colors,
    }))
}
