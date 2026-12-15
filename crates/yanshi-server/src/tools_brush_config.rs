//! 笔刷动力学曲线、预设与引擎能力查询/配置工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn read_get_brush_dynamics(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let format = optional_str(args, "format").unwrap_or_else(|| "json".to_string());
    let (name, brush) = load_brush(ctx.workspace, &brush_name)?;
    if format == "myb" {
        let text = hokusai::myb::to_string_pretty(&brush).map_err(|error| {
            err_detail!(
                PreconditionFailed,
                format!("{name} 序列化 .myb 失败：{error}")
            )
        })?;
        return Ok(json!({
            "ok": true,
            "brush": name,
            "format": "myb",
            "myb": text,
            "note": "完整 .myb（含未知设置/输入的无损保留）；base_value 是解析时补过 libmypaint 缺省后的有效值",
        }));
    }
    if format != "json" {
        bail_invalid!("format 只支持 json（缺省）/ myb（给了 {format}）");
    }
    let points_json = |points: &[(f32, f32)]| -> Value {
        json!(points
            .iter()
            .map(|(x, y)| json!([x, y]))
            .collect::<Vec<_>>())
    };
    let mut settings = serde_json::Map::new();
    let mut with_inputs = 0usize;
    for setting in hokusai::BrushSetting::ALL {
        let value = brush.get(*setting);
        let mut inputs = serde_json::Map::new();
        for mapping in &value.inputs {
            inputs.insert(
                mapping.input.cname().to_string(),
                points_json(&mapping.points),
            );
        }
        if !inputs.is_empty() {
            with_inputs += 1;
        }
        let mut unknown_inputs = serde_json::Map::new();
        for (input_name, points) in &value.unknown_inputs {
            unknown_inputs.insert(input_name.clone(), points_json(points));
        }
        settings.insert(
            setting.cname().to_string(),
            json!({
                "base_value": value.base_value,
                "inputs": inputs,
                "unknown_inputs": unknown_inputs,
            }),
        );
    }
    let mut unknown_settings = serde_json::Map::new();
    for (setting_name, unknown) in &brush.unknown_settings {
        let mut inputs = serde_json::Map::new();
        for (input_name, points) in &unknown.inputs {
            inputs.insert(input_name.clone(), points_json(points));
        }
        unknown_settings.insert(
            setting_name.clone(),
            json!({"base_value": unknown.base_value, "inputs": inputs}),
        );
    }
    Ok(json!({
        "ok": true,
        "brush": name,
        "format": "json",
        "count": settings.len(),
        "with_inputs": with_inputs,
        "settings": settings,
        "unknown_settings": unknown_settings,
        "note": "inputs 里的点是 [输入值, 偏移]（原始偏移，不是倍率）；unknown_inputs / unknown_settings 是引擎不认识、只保留不求值的部分",
    }))
}

pub(super) fn write_set_brush_curve(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let setting_name = require_str(args, "setting")?;
    let input_name = require_str(args, "input")?;
    let setting = hokusai::BrushSetting::from_cname(&setting_name).ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            format!(
                "未知笔刷设置 {setting_name} ⇒ 用 get_brush_dynamics 看全部 {} 项规范名",
                hokusai::BrushSetting::ALL.len()
            )
        )
    })?;
    if hokusai::BrushInput::from_cname(&input_name).is_none() {
        let known: Vec<&str> = hokusai::BrushInput::ALL.iter().map(|i| i.cname()).collect();
        bail_invalid!(
            "未知输入 {input_name} ⇒ 已知输入共 {} 个：{}",
            known.len(),
            known.join(" / ")
        );
    }
    let raw_points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "points 必须是 [[输入值, 偏移], …] 数组".to_string()
            )
        })?;
    if raw_points.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            "points 至少要有一个点".to_string()
        ));
    }
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(raw_points.len());
    for (index, pair) in raw_points.iter().enumerate() {
        let pair = pair.as_array().ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("points[{index}] 必须是 [输入值, 偏移]")
            )
        })?;
        let (Some(x), Some(y)) = (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) else {
            bail_invalid!("points[{index}] 必须是 [数字, 数字]");
        };
        if !x.is_finite() || !y.is_finite() {
            bail_invalid!("points[{index}] 必须是有限数字");
        }
        points.push((x, y));
    }
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (name, mut data) = load_brush_json(ctx, &brush_name)?;
    let (_, parsed) = load_brush(ctx.workspace, &brush_name)?;
    let Some(settings) = data.get_mut("settings").and_then(Value::as_object_mut) else {
        return Err(err_detail!(
            InvalidArgument,
            "这份 .myb 里没有 settings 对象".to_string()
        ));
    };
    let entry = settings
        .entry(setting_name.clone())
        .or_insert_with(|| json!({"base_value": parsed.get(setting).base_value, "inputs": {}}));
    if entry.get("inputs").is_none() {
        entry["inputs"] = json!({});
    }
    let Some(inputs) = entry.get_mut("inputs").and_then(Value::as_object_mut) else {
        bail_invalid!("settings.{setting_name} 里没有 inputs 对象");
    };
    let created = !inputs.contains_key(&input_name);
    inputs.insert(
        input_name.clone(),
        json!(points
            .iter()
            .map(|(x, y)| json!([x, y]))
            .collect::<Vec<_>>()),
    );
    let imported = persist_brush_json(ctx, &name, &data)?;
    Ok(json!({
        "ok": true,
        "brush": name,
        "setting": setting_name,
        "input": input_name,
        "created_input": created,
        "points_written": points.len(),
        "imported": imported,
        "note": "写的是原始偏移（.myb 原生口径）；改的是工作区缓存里的同名笔刷（预设覆盖内置）；读回用 get_brush_dynamics",
    }))
}

pub(super) fn write_apply_curve_preset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    const SHAPES: [(&str, &[(f64, f64)]); 6] = [
        ("linear", &[(0.0, 0.5), (1.0, 1.0)]),
        ("soft", &[(0.0, 0.3), (0.5, 0.8), (1.0, 1.5)]),
        ("hard", &[(0.0, 0.8), (0.5, 1.1), (1.0, 1.2)]),
        ("ease-in", &[(0.0, 0.2), (0.5, 0.55), (1.0, 1.5)]),
        ("ease-out", &[(0.0, 0.8), (0.5, 1.3), (1.0, 1.5)]),
        (
            "s-curve",
            &[
                (0.0, 0.25),
                (0.25, 0.45),
                (0.5, 0.85),
                (0.75, 1.25),
                (1.0, 1.5),
            ],
        ),
    ];
    const TARGETS: [&str; 7] = [
        "size_pressure",
        "opacity_pressure",
        "tilt_size",
        "size_speed",
        "opacity_speed",
        "opacity_multiply_pressure",
        "smudge_stroke",
    ];
    let brush_name = require_str(args, "brush")?;
    let shape_name = require_str(args, "shape")?;
    let shape_key = if shape_name == "ease-in-out" {
        "s-curve"
    } else {
        shape_name.as_str()
    };
    let Some((_, knots)) = SHAPES.iter().find(|(name, _)| *name == shape_key) else {
        let known: Vec<&str> = SHAPES.iter().map(|(name, _)| *name).collect();
        bail_invalid!(
            "未知曲线形状 {shape_name} ⇒ 可用：{}（另别名 ease-in-out = s-curve）",
            known.join(" / ")
        );
    };
    let target = optional_str(args, "target").unwrap_or_else(|| "size_pressure".to_string());
    if !TARGETS.contains(&target.as_str()) {
        bail_invalid!(
            "target 必须是七个语义键之一（{}）；任意 {{设置}}_{{输入}} 曲线用 set_brush_curve",
            TARGETS.join(" / ")
        );
    }
    let points: Vec<Value> = knots.iter().map(|(x, y)| json!([x, y])).collect();
    let applied = write_set_brush_dynamics(
        ctx,
        &json!({"brush": brush_name, "curve": { target.as_str(): points }}),
    )?;
    Ok(json!({
        "ok": true,
        "brush": applied["brush"],
        "shape": shape_key,
        "target": target,
        "points": points,
        "applied": applied["applied"],
        "note": "形状是倍率点列，已按 set_brush_dynamics 的口径（ln 转换）写进工作区缓存；精细调整用 set_brush_curve / set_brush_dynamics",
    }))
}

pub(super) fn write_set_brush_dynamics(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let curve = require_object(args, "curve")?;
    let (name, _brush) = load_brush(ctx.workspace, &brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到笔刷 {}：{error}", source.display())
        )
    })?;
    let mut data: Value = serde_json::from_str(&text).map_err(|error| {
        err_detail!(
            InvalidArgument,
            format!("{name} 不是合法的 .myb JSON：{error}")
        )
    })?;
    const MAPPING: [(&str, &str, &str); 7] = [
        ("size_pressure", "radius_logarithmic", "pressure"),
        ("opacity_pressure", "opaque", "pressure"),
        ("tilt_size", "radius_logarithmic", "tilt_declination"),
        ("size_speed", "radius_logarithmic", "speed1"),
        ("opacity_speed", "opaque", "speed1"),
        ("opacity_multiply_pressure", "opaque_multiply", "pressure"),
        ("smudge_stroke", "smudge", "stroke"),
    ];
    let mut applied: Vec<Value> = Vec::new();
    for (key, setting, input) in MAPPING {
        let Some(knots) = curve.get(key).and_then(Value::as_array) else {
            continue;
        };
        let mut points: Vec<Value> = Vec::new();
        for pair in knots {
            let Some(pair) = pair.as_array() else {
                continue;
            };
            let (Some(at), Some(factor)) = (
                pair.first().and_then(Value::as_f64),
                pair.get(1).and_then(Value::as_f64),
            ) else {
                bail_invalid!("{key} 的每一项都应当是 [输入值, 倍率]");
            };
            if factor <= 0.0 {
                bail_invalid!("{key} 的倍率必须 > 0（收到 {factor}）");
            }
            points.push(json!([at, factor.ln()]));
        }
        if points.is_empty() {
            bail_invalid!("{key} 一个点都没有 ⇒ 曲线没意义");
        }
        let Some(settings) = data.get_mut("settings").and_then(Value::as_object_mut) else {
            return Err(err_detail!(
                InvalidArgument,
                "这份 .myb 里没有 settings 对象".to_string()
            ));
        };
        let entry = settings
            .entry(setting.to_string())
            .or_insert_with(|| json!({"base_value": 0.0, "inputs": {}}));
        let Some(inputs) = entry.get_mut("inputs").and_then(Value::as_object_mut) else {
            bail_invalid!("settings.{setting} 里没有 inputs 对象");
        };
        inputs.insert(input.to_string(), Value::Array(points));
        applied.push(json!({"curve": key, "setting": setting, "input": input}));
    }
    {
        let rest: Vec<(String, Value)> = curve
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| !MAPPING.iter().any(|(key, _, _)| key == &k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for (key, knots) in rest {
            let mut splits = key.match_indices('_').map(|(i, _)| i).collect::<Vec<_>>();
            splits.reverse();
            for pos in splits {
                let (setting_name, input_name) = (&key[..pos], &key[pos + 1..]);
                if input_name.is_empty() {
                    continue;
                }
                if hokusai::BrushSetting::from_cname(setting_name).is_none() {
                    continue;
                }
                let has_input = data
                    .get("settings")
                    .and_then(|v| v.get(setting_name))
                    .and_then(|v| v.get("inputs"))
                    .and_then(Value::as_object)
                    .map(|o| o.contains_key(input_name))
                    .unwrap_or(false);
                if !has_input {
                    continue;
                }
                let mut points: Vec<Value> = Vec::new();
                let mut ok = true;
                for pair in knots.as_array().map(|v| v.as_slice()).unwrap_or(&[]) {
                    let Some(pair) = pair.as_array() else {
                        ok = false;
                        break;
                    };
                    let (Some(at), Some(factor)) = (
                        pair.first().and_then(Value::as_f64),
                        pair.get(1).and_then(Value::as_f64),
                    ) else {
                        ok = false;
                        break;
                    };
                    if factor <= 0.0 {
                        ok = false;
                        break;
                    }
                    points.push(json!([at, factor.ln()]));
                }
                if !ok || points.is_empty() {
                    continue;
                }
                if let Some(inputs) = data
                    .get_mut("settings")
                    .and_then(Value::as_object_mut)
                    .and_then(|m| m.get_mut(setting_name))
                    .and_then(|v| v.get_mut("inputs"))
                    .and_then(Value::as_object_mut)
                {
                    inputs.insert(input_name.to_string(), json!({ "points": points }));
                    applied
                        .push(json!({"curve": key, "setting": setting_name, "input": input_name}));
                }
                break;
            }
        }
    }
    if applied.is_empty() {
        return Err(err_detail!(InvalidArgument, "curve 里没有可识别的键 ⇒ 两种写法：① 七个语义键 size_pressure ／ opacity_pressure ／ tilt_size ／ size_speed ／ opacity_speed ／ opacity_multiply_pressure ／ smudge_stroke ✓；② **任意 `{设置}_{输入}`**（例 `radius_logarithmic_speed1`、`hardness_pressure`）✓ —— 设置名取自 MyPaint 动力学规范名（见 `docs/design/brush-params.md`），输入名沿用该笔 `inputs` 里的键 ✓" .to_string()));
    }
    let imported = persist_brush_json(ctx, &name, &data)?;
    Ok(json!({
        "ok": true,
        "brush": name,
        "applied": applied,
        "imported": imported,
        "note": "倍率已按 ln(倍率) 写进对数域偏移 ✓；改的是工作区缓存里的同名笔刷（预设覆盖内置 ✓）",
    }))
}

pub(super) fn read_list_engine_capabilities(
    _ctx: &mut ToolContext<'_>,
    _args: &Value,
) -> Result<Value> {
    let brush_settings: Vec<&str> = hokusai::BrushSetting::ALL
        .iter()
        .map(|setting| setting.cname())
        .collect();
    Ok(json!({
        "ok": true,
        "blend_modes": yanshi_render::blend::BlendMode::NAMES,
        "filters": yanshi_render::FILTER_NAMES,
        "adjustments": yanshi_render::ADJUSTMENT_NAMES,
        "retouch_kinds": yanshi_render::object::RETOUCH_KINDS,
        "liquify_kinds": yanshi_render::object::LIQUIFY_KINDS,
        "mediums": ["oil", "watercolor", "marker", "pencil", "pixel"],
        "example_mediums": ["example"],
        "dab_shape": {
            "supported": ["circle", "ellipse"],
            "verified_settings": ["elliptical_dab_ratio", "elliptical_dab_angle"],
            "unverified_settings": [],
            "note": "椭圆 dab 与角度都生效（外部复测实测：ratio=1 与 8 的像素不同、angle=0 与 90 得到\n                     明显不同的扁平笔触）。我此前把这两项列为 ignored 是错的——那只是'我没验证过'，\n                     不是'引擎不支持'。其余组合未逐一验证，标 unverified 而非 ignored。",
        },
        "retouch_kind_tools": {
            "clone_stamp": "clone_stamp",
            "heal": "heal_stamp",
            "smudge": "smudge",
            "erase": "erase",
        },
        "brush_aliases": BRUSH_ALIASES,
        "filters_needing_params": {
            "dehaze": ["air"],
        },
        "medium_params": {
            "names": ["color", "color_mixing", "color_space", "color_to", "layer_id", "load", "medium", "object_id", "points", "size", "smooth", "symmetry", "texture", "wetness"],
            "load": "0..1（缺省 1；越画越少）",
            "wetness": "0..1（缺省 0.4）",
            "color_mixing": ["rgb", "linear", "pigment"],
            "color_space": ["srgb", "linear"],
        },
        "brush_settings": brush_settings,
        "counts": {
            "blend_modes": yanshi_render::blend::BlendMode::NAMES.len(),
            "filters": yanshi_render::FILTER_NAMES.len(),
            "adjustments": yanshi_render::ADJUSTMENT_NAMES.len(),
            "retouch_kinds": yanshi_render::object::RETOUCH_KINDS.len(),
            "liquify_kinds": yanshi_render::object::LIQUIFY_KINDS.len(),
            "brush_settings": hokusai::BrushSetting::ALL.len(),
        },
        "note": "每个列表都引用引擎常量 ✓；加一种只改一处 ✓；example-dab 是示例介质，不是给成品用的 ✗",
    }))
}

pub(super) fn read_get_brush_settings(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let (name, _brush) = load_brush(ctx.workspace, &brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到笔刷 {}：{error}", source.display())
        )
    })?;
    let parsed = hokusai::myb::from_str(&text).map_err(|error| {
        err_detail!(InvalidArgument, format!("{name} 不是合法的 .myb：{error}"))
    })?;
    let raw: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
    let mut settings = serde_json::Map::new();
    let mut known: Vec<&str> = Vec::new();
    for setting in hokusai::BrushSetting::ALL {
        let cname = setting.cname();
        known.push(cname);
        settings.insert(
            cname.to_owned(),
            json!({"base_value": parsed.get(*setting).base_value}),
        );
    }
    let mut unknown: Vec<Value> = Vec::new();
    if let Some(map) = raw.get("settings").and_then(Value::as_object) {
        for key in map.keys() {
            if !known.contains(&key.as_str()) {
                unknown.push(json!(key));
            }
        }
    }
    Ok(json!({
        "ok": true,
        "brush": name,
        "count": settings.len(),
        "settings": settings,
        "unknown": unknown,
        "note": "全部规范名即引擎（hokusai）实现的 MyPaint 动力学 ✓；unknown 是引擎不认识、会被忽略的键 ✓",
    }))
}

pub(super) fn write_set_brush_setting(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let setting = require_str(args, "setting")?;
    let value = args
        .get("value")
        .and_then(Value::as_f64)
        .ok_or_else(|| err_detail!(InvalidArgument, "value 必须是数字".to_string()))?;
    let canonical = hokusai::BrushSetting::from_cname(&setting).ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            format!(
                "未知笔刷设置 {setting} ⇒ 用 get_brush_settings 看可用名字（共 {} 项）",
                hokusai::BrushSetting::ALL.len()
            )
        )
    })?;
    let (name, _brush) = load_brush(ctx.workspace, &brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到笔刷 {}：{error}", source.display())
        )
    })?;
    let mut data: Value = serde_json::from_str(&text).map_err(|error| {
        err_detail!(
            InvalidArgument,
            format!("{name} 不是合法的 .myb JSON：{error}")
        )
    })?;
    let Some(settings) = data.get_mut("settings").and_then(Value::as_object_mut) else {
        return Err(err_detail!(
            InvalidArgument,
            "这份 .myb 里没有 settings 对象".to_string()
        ));
    };
    let entry = settings
        .entry(canonical.cname().to_string())
        .or_insert_with(|| json!({"base_value": 0.0, "inputs": {}}));
    let Some(slot) = entry.get_mut("base_value") else {
        bail_invalid!("settings.{} 里没有 base_value", canonical.cname());
    };
    *slot = json!(value);
    let imported = persist_brush_json(ctx, &name, &data)?;
    Ok(json!({
        "ok": true,
        "brush": name,
        "setting": canonical.cname(),
        "value": value,
        "imported": imported,
        "note": "只改了 base_value ✓；inputs 动力学曲线未动 ✓（那归 set_brush_dynamics）",
    }))
}
