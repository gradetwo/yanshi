//! 参数校验、几何与颜色合法性检查、坐标/矩形解析与分层统计。

use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use yanshi_core::{Bbox, ObjectType, Result, YanshiError};

pub(super) fn normalize_shape_bbox(data: &mut Value) {
    if let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) {
        let flat = ["x", "y", "w", "h"]
            .iter()
            .all(|key| geometry.get(*key).and_then(Value::as_f64).is_some());
        if flat && geometry.get("bbox").is_none() {
            let number = |key: &str| geometry.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            geometry.insert(
                "bbox".to_owned(),
                json!({"x": number("x"), "y": number("y"), "w": number("w"), "h": number("h")}),
            );
        }
    }
    if let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) {
        if geometry.get("kind").and_then(Value::as_str) == Some("path")
            && geometry.get("subpaths").is_none()
        {
            if let Some(d) = geometry.get("d").and_then(Value::as_str).map(str::to_owned) {
                if let Ok(subpaths) = parse_svg_d(&d) {
                    geometry.insert("subpaths".to_owned(), subpaths);
                    geometry.remove("d");
                }
            }
        }
    }
    if let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) {
        if geometry.get("kind").and_then(Value::as_str) == Some("path")
            && geometry.get("bbox").is_none()
        {
            let snapshot = Value::Object(geometry.clone());
            if let Ok(parsed) = yanshi_render::object::parse_path_subpaths(&snapshot) {
                if let Some((x, y, w, h)) =
                    yanshi_render::object::path_control_bbox(&parsed.subpaths)
                {
                    geometry.insert("bbox".to_owned(), json!({"x": x, "y": y, "w": w, "h": h}));
                }
            }
        }
    }
    let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) else {
        return;
    };
    let Some(values) = geometry.get("bbox").and_then(Value::as_array).cloned() else {
        return;
    };
    if values.len() < 4 {
        return;
    }
    let number = |index: usize| values.get(index).and_then(Value::as_f64).unwrap_or(0.0);
    geometry.insert(
        "bbox".to_owned(),
        json!({"x": number(0), "y": number(1), "w": number(2), "h": number(3)}),
    );
}

pub(super) fn validate_shape_geometry(data: &Value) -> Result<()> {
    let geometry = data.get("geometry").ok_or_else(|| {
        err_detail!(InvalidArgument, "形状缺少 geometry ✓：应形如 {\"kind\":\"rect\",\"bbox\":{\"x\":0,\"y\":0,\"w\":40,\"h\":30}}")
    })?;
    let geometry = geometry.as_object().ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "geometry 必须是对象 ✓（含 kind 与其尺寸字段）"
        )
    })?;
    let kind = geometry
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "geometry 缺少 kind ✓：可用 rect / ellipse / polygon / path"
            )
        })?;
    match kind {
        "rect" | "ellipse" => {
            let bbox = geometry.get("bbox").and_then(|bbox| {
                if let Some(values) = bbox.as_array() {
                    Some((
                        values.first()?.as_f64()?,
                        values.get(1)?.as_f64()?,
                        values.get(2)?.as_f64()?,
                        values.get(3)?.as_f64()?,
                    ))
                } else {
                    let object = bbox.as_object()?;
                    let pick = |long: &str, short: &str| {
                        object
                            .get(long)
                            .or_else(|| object.get(short))
                            .and_then(Value::as_f64)
                    };
                    Some((
                        pick("x", "x")?,
                        pick("y", "y")?,
                        pick("width", "w")?,
                        pick("height", "h")?,
                    ))
                }
            });
            let Some((_, _, w, h)) = bbox else {
                bail_invalid!("{kind} 形状需要 geometry.bbox ✓，形如 {{\"x\":0,\"y\":0,\"w\":40,\"h\":30}} 或 [0,0,40,30]");
            };
            if !(w > 0.0 && h > 0.0) {
                bail_invalid!("{kind} 形状的 bbox 宽高必须大于 0 ✓（实测 w={w}、h={h}）");
            }
        }
        "polygon" => {
            let count = geometry
                .get("points")
                .and_then(Value::as_array)
                .map(|points| points.len())
                .unwrap_or(0);
            if count < 3 {
                bail_invalid!(
                    "{kind} 形状需要 geometry.points ✓（至少 3 个 [x,y] 点，实测 {count} 个）"
                );
            }
        }
        "path" => {
            if let Some(d_value) = geometry.get("d") {
                if geometry.get("subpaths").is_some() {
                    return Err(err_detail!(
                        InvalidArgument,
                        "path 几何的 d 与 subpaths 只能给一个（二选一）".to_owned()
                    ));
                }
                let Some(d_str) = d_value.as_str() else {
                    return Err(err_detail!(
                        InvalidArgument,
                        "path 几何的 d 必须是字符串".to_owned()
                    ));
                };
                let subpaths = parse_svg_d(d_str).map_err(|reason| {
                    err_detail!(InvalidArgument, format!("path 几何非法：{reason}"))
                })?;
                let mut synthesized = serde_json::Map::new();
                synthesized.insert("subpaths".to_owned(), subpaths);
                if let Some(rule) = geometry.get("fill_rule") {
                    synthesized.insert("fill_rule".to_owned(), rule.clone());
                }
                if let Err(reason) =
                    yanshi_render::object::parse_path_subpaths(&Value::Object(synthesized))
                {
                    bail_invalid!("path 几何非法：{reason}");
                }
                return Ok(());
            }
            let geometry_value = Value::Object(geometry.clone());
            if let Err(reason) = yanshi_render::object::parse_path_subpaths(&geometry_value) {
                bail_invalid!("path 几何非法：{reason}");
            }
        }
        other => {
            bail_invalid!("未知的形状 kind：{other} ✓（可用 rect / ellipse / polygon / path）");
        }
    }
    Ok(())
}

pub(super) fn validate_colors(data: &Value) -> Result<()> {
    for key in ["color", "stroke_color", "fill_color", "background_color"] {
        if let Some(value) = data.get(key) {
            if value.is_null() {
                continue;
            }
            if let Some(message) = yanshi_render::color::color_error(value) {
                bail_invalid!("data.{key} {message}");
            }
        }
    }
    Ok(())
}

pub(super) fn missing(key: &str) -> YanshiError {
    err_detail!(InvalidArgument, format!("缺少必填参数 {key}"))
}

pub(super) fn missing_layer_id_with_layers(
    ctx: &mut ToolContext<'_>,
    error: YanshiError,
) -> YanshiError {
    let Some(detail) = error.context.detail.clone() else {
        return error;
    };
    if detail != "缺少必填参数 layer_id" {
        return error;
    }
    let Ok(state) = document_state(ctx) else {
        return error;
    };
    let existing: Vec<String> = state
        .alive_layers()
        .iter()
        .map(|layer| layer.id.clone())
        .collect();
    let mut error = error;
    error.context.detail = Some(if existing.is_empty() {
        format!("{detail} ⇒ 现有图层：（一个都没有）")
    } else {
        format!("{detail} ⇒ 现有图层：{}", existing.join(", "))
    });
    error
}

pub(super) fn parse_position(value: &Value) -> (f64, f64) {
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
}

pub(super) fn parse_bbox(value: &Value) -> Result<Bbox> {
    if let Some(bbox) = Bbox::from_value(value) {
        return Ok(bbox);
    }
    if let Some(array) = value.as_array() {
        if array.len() == 4 {
            let numbers: Vec<f64> = array.iter().filter_map(Value::as_f64).collect();
            if numbers.len() == 4 {
                return Ok(Bbox::new(numbers[0], numbers[1], numbers[2], numbers[3]));
            }
        }
    }
    Err(err_detail!(
        InvalidArgument,
        "region 必须是 {x,y,w,h} 或 [x,y,w,h]"
    ))
}

pub(super) const FRAMEWORK_PARAMS: [&str; 3] = ["doc_id", "actor", "session"];

/// 参数对象必须是 JSON 对象（工具层统一入口校验）。
pub fn validate_args(spec: &ToolSpec, args: &Value) -> Result<()> {
    let object = args_object(args)?;
    for key in object.keys() {
        if FRAMEWORK_PARAMS.contains(&key.as_str()) {
            continue;
        }
        if !spec.params.iter().any(|param| param.name == key) {
            let accepted: Vec<&str> = spec.params.iter().map(|param| param.name).collect();
            let mut detail = format!(
                "{} 不接受参数 {key}（拼写错误？）；可用参数：{}；框架级参数：{}",
                spec.name,
                if accepted.is_empty() {
                    "无".to_owned()
                } else {
                    accepted.join(", ")
                },
                FRAMEWORK_PARAMS.join(", ")
            );
            if spec.name == "batch" {
                let owners: Vec<&str> = tools_registry::ALL_TOOLS
                    .iter()
                    .filter(|other| other.name != spec.name)
                    .filter(|other| other.params.iter().any(|param| param.name == key))
                    .map(|other| other.name)
                    .take(4)
                    .collect();
                if !owners.is_empty() {
                    detail.push_str(&format!(
                        "；提示：{key} 是子工具参数（如 {} 接受该参数），请放在 calls 内各笔 arguments 里",
                        owners.join("、")
                    ));
                }
            }
            return Err(err_detail!(InvalidArgument, detail));
        }
    }
    for param in spec.params {
        let Some(value) = object.get(param.name) else {
            if param.required {
                return Err(missing(param.name));
            }
            continue;
        };
        if value.is_null() && !param.required {
            continue;
        }
        let matches = match param.kind {
            ParamKind::String => value.is_string(),
            ParamKind::Integer => {
                value.is_i64()
                    || value.is_u64()
                    || value.as_f64().is_some_and(|number| number.fract() == 0.0)
            }
            ParamKind::Number => value.is_number(),
            ParamKind::Boolean => value.is_boolean(),
            ParamKind::Object => value.is_object(),
            ParamKind::Array => value.is_array(),
            ParamKind::Any => true,
        };
        if !matches {
            bail_invalid!(
                "参数 {} 类型应为 {}，实际为 {}",
                param.name,
                param.kind.json_type(),
                json_type_name(value)
            );
        }
    }
    Ok(())
}

pub(super) fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// 工具统计（10.2 的暴露分层效果）。
pub fn profile_summary(registry: &ToolRegistry) -> Value {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for tool in registry.tools() {
        *counts.entry(tool.profile.as_str().to_owned()).or_insert(0) += 1;
    }
    json!({
        "profiles": registry.profiles().iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
        "count": registry.len(),
        "by_profile": counts,
    })
}

pub(super) fn object_type_name(object_type: ObjectType) -> &'static str {
    match object_type {
        ObjectType::Stroke => "stroke",
        ObjectType::Shape => "shape",
        ObjectType::Text => "text",
        ObjectType::Adjustment => "adjustment",
        ObjectType::Filter => "filter",
        ObjectType::RasterPatch => "raster_patch",
        ObjectType::Retouch => "retouch",
        ObjectType::Liquify => "liquify",
        ObjectType::Instance => "instance",
        ObjectType::Group => "group",
        ObjectType::Path => "path",
    }
}
