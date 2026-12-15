//! **风格预设系统**（设计文档 `docs/design/style-preset-system.md`）。

use super::*;
use serde::{Deserialize, Serialize};

const BUILTIN_PRESETS_JSON: &str = include_str!("../data/style-presets.json");

const PRESET_DIR_ENV: &str = "YANSHI_PRESET_DIR";

const PRESET_FILE_NAME: &str = "style-presets.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PresetOp {
    /// `"adjustment"` 或 `"filter"`。
    pub kind: String,
    /// 调整/滤镜类型名（必须在内核名单内，加载时校验）。
    #[serde(rename = "type")]
    pub type_name: String,
    /// 配方参数（strength = 1 的值）。
    pub params: Value,
    /// 可插值参数的中性值（键是 `params` 的子集）；不在此表里的键是固定参数。
    #[serde(default)]
    pub neutral: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct KnobTarget {
    /// 风格段操作下标（0 起）。
    pub op: usize,
    /// 目标参数键。
    pub param: String,
    /// `[低端值, 高端值]`：旋钮取 min 时得低端、取 max 时得高端，中间线性。
    pub range: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PresetKnob {
    /// 旋钮 id（调用方在 `knobs` 对象里用它）。
    pub id: String,
    /// 显示名。
    pub label: String,
    /// 说明（说清它动什么、慎用什么）。
    pub description: String,
    /// 取值下限。
    pub min: f64,
    /// 取值上限。
    pub max: f64,
    /// 缺省值（只作展示/建议；调用方没给这个旋钮时**配方值原样生效**，不用缺省值覆盖）。
    pub default: f64,
    /// 映射目标（可多个参数同动）。
    pub targets: Vec<KnobTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct StylePreset {
    /// 唯一 id（ASCII 小写下划线）。
    pub id: String,
    /// 中文名。
    pub name_zh: String,
    /// 英文名。
    pub name_en: String,
    /// 状态：`established` / `fixed_v2` / `needs_review`（如实标注，不装成品）。
    pub status: String,
    /// 题材/风格标签（`list_presets` 按它筛）。
    pub tags: Vec<String>,
    /// 适用题材。
    pub suitable: Vec<String>,
    /// 慎用题材/失败模式。
    pub caution: Vec<String>,
    /// 一句话说明。
    pub description: String,
    /// 实测结论、硬约束与 unsupported 技法（如实标注没有对应能力的部分）。
    pub notes: String,
    /// 修正段：`baseline` 是 `full` 或 `light`，`ops` 不参与 strength 插值。
    pub correction: CorrectionSegment,
    /// 风格段操作（参与 strength 插值与 knobs 覆盖）。
    pub style_ops: Vec<PresetOp>,
    /// 语义旋钮（每套 2 个）。
    #[serde(default)]
    pub knobs: Vec<PresetKnob>,
    /// 来源：`builtin` 或 `external`（加载时回填，不在数据文件里写）。
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CorrectionSegment {
    /// 基线种类：`full`（全量）或 `light`（轻校正，灰纱批次的教训）。
    pub baseline: String,
    /// 修正操作（原样落成，不插值）。
    pub ops: Vec<PresetOp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PresetLibrary {
    /// 格式版本。
    pub version: u32,
    /// 数据来源说明。
    pub source: String,
    /// 全部预设。
    pub presets: Vec<StylePreset>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct ExpandedOp {
    /// 段：`correction` 或 `style`。
    pub segment: String,
    /// 段内序号（0 起）。
    pub index: usize,
    /// `"adjustment"` 或 `"filter"`。
    pub kind: String,
    /// 类型名。
    #[serde(rename = "type")]
    pub type_name: String,
    /// 展开后的实际参数（已插值/覆盖/钳制）。
    pub params: Value,
    /// 确定性对象 id：`preset_<id>_<c|s>_<序号>_<类型>`。
    pub object_id: String,
}

fn preset_err(detail: String) -> YanshiError {
    crate::tools::err_detail!(InvalidArgument, detail)
}

pub(super) fn load_preset_library() -> Result<PresetLibrary> {
    let mut library: PresetLibrary = serde_json::from_str(BUILTIN_PRESETS_JSON)
        .map_err(|e| preset_err(format!("内置预设库解析失败（数据文件损坏）：{e}")))?;
    for preset in &mut library.presets {
        preset.source = "builtin".to_owned();
    }
    if let Ok(dir) = std::env::var(PRESET_DIR_ENV) {
        if !dir.trim().is_empty() {
            let path = std::path::Path::new(&dir).join(PRESET_FILE_NAME);
            if !path.exists() {
                return Err(preset_err(format!(
                    "{PRESET_DIR_ENV} 已设置为「{dir}」，但其中缺少预设文件 {}（不会静默忽略外挂目录）",
                    path.display()
                )));
            }
            let text = std::fs::read_to_string(&path).map_err(|e| {
                preset_err(format!("外挂预设文件 {} 读取失败：{e}", path.display()))
            })?;
            let external: PresetLibrary = serde_json::from_str(&text).map_err(|e| {
                preset_err(format!("外挂预设文件 {} 解析失败：{e}", path.display()))
            })?;
            for mut preset in external.presets {
                preset.source = "external".to_owned();
                if let Some(slot) = library.presets.iter_mut().find(|p| p.id == preset.id) {
                    *slot = preset;
                } else {
                    library.presets.push(preset);
                }
            }
        }
    }
    validate_library(&library)?;
    Ok(library)
}

fn validate_library(library: &PresetLibrary) -> Result<()> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for preset in &library.presets {
        if !seen.insert(preset.id.as_str()) {
            return Err(preset_err(format!("预设 id 重复：「{}」", preset.id)));
        }
        if !["established", "fixed_v2", "needs_review"].contains(&preset.status.as_str()) {
            return Err(preset_err(format!(
                "预设「{}」的 status 非法：「{}」（只能是 established / fixed_v2 / needs_review）",
                preset.id, preset.status
            )));
        }
        if preset.correction.baseline != "full" && preset.correction.baseline != "light" {
            return Err(preset_err(format!(
                "预设「{}」的 correction.baseline 非法：「{}」（只能是 full / light）",
                preset.id, preset.correction.baseline
            )));
        }
        let all_ops = preset.correction.ops.iter().chain(preset.style_ops.iter());
        for op in all_ops {
            let supported = match op.kind.as_str() {
                "adjustment" => yanshi_render::ADJUSTMENT_NAMES.contains(&op.type_name.as_str()),
                "filter" => yanshi_render::FILTER_NAMES.contains(&op.type_name.as_str()),
                other => {
                    return Err(preset_err(format!(
                        "预设「{}」的操作 kind 非法：「{other}」（只能是 adjustment / filter）",
                        preset.id
                    )));
                }
            };
            if !supported {
                return Err(preset_err(format!(
                    "预设「{}」用了内核不支持的{}：「{}」",
                    preset.id, op.kind, op.type_name
                )));
            }
            let Some(params) = op.params.as_object() else {
                return Err(preset_err(format!(
                    "预设「{}」的 {} 操作 params 必须是对象",
                    preset.id, op.type_name
                )));
            };
            for key in op.neutral.keys() {
                if !params.contains_key(key) {
                    return Err(preset_err(format!(
                        "预设「{}」的 {} 操作 neutral 声明了参数里没有的键「{key}」",
                        preset.id, op.type_name
                    )));
                }
            }
        }
        for knob in &preset.knobs {
            if knob.min >= knob.max || !(knob.min..=knob.max).contains(&knob.default) {
                return Err(preset_err(format!(
                    "预设「{}」的旋钮「{}」区间非法：min {} / max {} / default {}",
                    preset.id, knob.id, knob.min, knob.max, knob.default
                )));
            }
            for target in &knob.targets {
                let Some(op) = preset.style_ops.get(target.op) else {
                    return Err(preset_err(format!(
                        "预设「{}」的旋钮「{}」指向不存在的风格段操作下标 {}（共 {} 笔）",
                        preset.id,
                        knob.id,
                        target.op,
                        preset.style_ops.len()
                    )));
                };
                if !op
                    .params
                    .as_object()
                    .is_some_and(|m| m.contains_key(&target.param))
                {
                    return Err(preset_err(format!(
                        "预设「{}」的旋钮「{}」指向 {} 操作里没有的参数「{}」",
                        preset.id, knob.id, op.type_name, target.param
                    )));
                }
                if target.range.len() != 2 {
                    return Err(preset_err(format!(
                        "预设「{}」的旋钮「{}」的 range 必须是 [低端, 高端] 两项，得到 {} 项",
                        preset.id,
                        knob.id,
                        target.range.len()
                    )));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn find_preset<'a>(
    library: &'a PresetLibrary,
    preset_id: &str,
) -> Result<&'a StylePreset> {
    library
        .presets
        .iter()
        .find(|p| p.id == preset_id)
        .ok_or_else(|| {
            preset_err(format!(
                "未知预设 preset_id：「{preset_id}」；可用预设共 {} 套：{}",
                library.presets.len(),
                library
                    .presets
                    .iter()
                    .map(|p| p.id.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            ))
        })
}

fn interpolate(recipe: &Value, neutral: &Value, t: f64, what: &str) -> Result<Value> {
    match (recipe, neutral) {
        (Value::Number(r), Value::Number(n)) => {
            let (r, n) = (r.as_f64().unwrap_or(0.0), n.as_f64().unwrap_or(0.0));
            Ok(json!(n + (r - n) * t))
        }
        (Value::Array(r), Value::Array(n)) => {
            if r.len() != n.len() {
                return Err(preset_err(format!(
                    "{what} 的配方值与中性值长度不一致（{} vs {}），无法逐分量插值",
                    r.len(),
                    n.len()
                )));
            }
            let mut out = Vec::with_capacity(r.len());
            for (i, (rv, nv)) in r.iter().zip(n.iter()).enumerate() {
                out.push(interpolate(rv, nv, t, &format!("{what}[{i}]"))?);
            }
            Ok(Value::Array(out))
        }
        (Value::Object(r), Value::Object(n)) => {
            let mut out = Map::new();
            for (key, rv) in r {
                let Some(nv) = n.get(key) else {
                    return Err(preset_err(format!(
                        "{what} 的中性值缺少键「{key}」，无法插值"
                    )));
                };
                out.insert(
                    key.clone(),
                    interpolate(rv, nv, t, &format!("{what}.{key}"))?,
                );
            }
            Ok(Value::Object(out))
        }
        (r, n) => {
            if r == n {
                Ok(r.clone())
            } else {
                Err(preset_err(format!(
                    "{what} 是非数值参数（配方 {r} vs 中性 {n}），不能用 strength 插值；\
                     请把它移出 neutral（作固定参数）或改配方让两端相等"
                )))
            }
        }
    }
}

fn interpolate_range(low: &Value, high: &Value, t: f64, what: &str) -> Result<Value> {
    interpolate(high, low, t, what)
}

fn clamp_params(kind: &str, type_name: &str, params: &mut Value) {
    let checks: &[(&str, f64, f64)] = match (kind, type_name) {
        (_, "brightness_contrast") => &[("brightness", -1.0, 1.0), ("contrast", 0.0, 8.0)],
        (_, "saturation") => &[("amount", 0.0, 8.0)],
        (_, "vibrance") => &[("amount", 0.0, 2.0)],
        (_, "exposure") => &[("ev", -10.0, 10.0)],
        (_, "white_balance") => &[("temperature", -1.0, 1.0), ("tint", -1.0, 1.0)],
        (_, "shadows_highlights") => &[("shadows", -1.0, 1.0), ("highlights", -1.0, 1.0)],
        (_, "levels") => &[
            ("black", 0.0, 0.99),
            ("white", 0.01, 1.0),
            ("gamma", 0.01, 10.0),
        ],
        (_, "hsl") => &[
            ("hue", -360.0, 360.0),
            ("saturation", 0.0, 8.0),
            ("lightness", -1.0, 1.0),
        ],
        (_, "split_toning") => &[("balance", -1.0, 1.0), ("amount", 0.0, 1.0)],
        (_, "black_and_white") => &[("amount", 0.0, 1.0)],
        (_, "dehaze") | (_, "clarity") | (_, "texture") => &[("amount", -1.0, 1.0)],
        (_, "film_grain") => &[("amount", 0.0, 1.0), ("size", 1.0, 8.0)],
        (_, "noise") => &[("amount", 0.0, 1.0)],
        (_, "vignette") => &[
            ("strength", 0.0, 1.0),
            ("radius", 0.0, 2.0),
            ("softness", 0.02, 2.0),
        ],
        (_, "glow") => &[
            ("threshold", 0.0, 1.0),
            ("radius", 1.0, 64.0),
            ("intensity", 0.0, 4.0),
        ],
        (_, "sharpen") => &[("amount", 0.0, 5.0), ("radius", 1.0, 8.0)],
        _ => &[],
    };
    if let Some(object) = params.as_object_mut() {
        for (key, low, high) in checks {
            if let Some(value) = object.get(*key).and_then(Value::as_f64) {
                let clamped = value.clamp(*low, *high);
                if clamped != value {
                    object.insert(key.to_string(), json!(clamped));
                }
            }
        }
        for band in ["shadows", "midtones", "highlights"] {
            if let Some(array) = object.get_mut(band).and_then(Value::as_array_mut) {
                for component in array.iter_mut() {
                    if let Some(v) = component.as_f64() {
                        *component = json!(v.clamp(-1.0, 1.0));
                    }
                }
            }
        }
    }
}

pub(super) fn expand_preset(
    preset: &StylePreset,
    strength: f64,
    knobs: &Map<String, Value>,
    include_correction: bool,
) -> Result<Vec<ExpandedOp>> {
    if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
        return Err(preset_err(format!(
            "预设「{}」的 strength 必须是 [0, 1] 内的有限数，得到 {strength}",
            preset.id
        )));
    }
    for (key, value) in knobs {
        let Some(knob) = preset.knobs.iter().find(|k| &k.id == key) else {
            return Err(preset_err(format!(
                "预设「{}」没有旋钮「{key}」；可用旋钮：{}",
                preset.id,
                preset
                    .knobs
                    .iter()
                    .map(|k| k.id.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            )));
        };
        let Some(v) = value.as_f64() else {
            return Err(preset_err(format!(
                "预设「{}」的旋钮「{key}」必须是数字，得到 {value}",
                preset.id
            )));
        };
        if !v.is_finite() || !(knob.min..=knob.max).contains(&v) {
            return Err(preset_err(format!(
                "预设「{}」的旋钮「{key}」必须在 [{}, {}] 内，得到 {v}",
                preset.id, knob.min, knob.max
            )));
        }
    }

    let mut ops: Vec<ExpandedOp> = Vec::new();
    if include_correction {
        for (index, op) in preset.correction.ops.iter().enumerate() {
            let mut params = op.params.clone();
            clamp_params(&op.kind, &op.type_name, &mut params);
            ops.push(ExpandedOp {
                segment: "correction".to_owned(),
                index,
                kind: op.kind.clone(),
                type_name: op.type_name.clone(),
                params,
                object_id: format!("preset_{}_c_{index:02}_{}", preset.id, op.type_name),
            });
        }
    }
    for (index, op) in preset.style_ops.iter().enumerate() {
        let Some(recipe) = op.params.as_object() else {
            return Err(preset_err(format!(
                "预设「{}」的 {} 操作 params 必须是对象",
                preset.id, op.type_name
            )));
        };
        let mut expanded = Map::new();
        for (key, recipe_value) in recipe {
            let value = if let Some(neutral_value) = op.neutral.get(key) {
                interpolate(
                    recipe_value,
                    neutral_value,
                    strength,
                    &format!("预设「{}」{} 的参数 {key}", preset.id, op.type_name),
                )?
            } else if op.type_name == "black_and_white" && key == "amount" {
                interpolate(
                    recipe_value,
                    &json!(0),
                    strength,
                    &format!("预设「{}」{} 的参数 {key}", preset.id, op.type_name),
                )?
            } else {
                recipe_value.clone() // 固定参数：strength 不动
            };
            expanded.insert(key.clone(), value);
        }
        ops.push(ExpandedOp {
            segment: "style".to_owned(),
            index,
            kind: op.kind.clone(),
            type_name: op.type_name.clone(),
            params: Value::Object(expanded),
            object_id: format!("preset_{}_s_{index:02}_{}", preset.id, op.type_name),
        });
    }
    for (key, value) in knobs {
        let knob = preset
            .knobs
            .iter()
            .find(|k| &k.id == key)
            .expect("旋钮已在上方校验过");
        let v = value.as_f64().expect("旋钮值已在上方校验过");
        let t = (v - knob.min) / (knob.max - knob.min);
        for target in &knob.targets {
            let op = ops
                .iter_mut()
                .find(|o| o.segment == "style" && o.index == target.op)
                .expect("旋钮目标已在库校验时确认存在");
            let mapped = interpolate_range(
                &target.range[0],
                &target.range[1],
                t,
                &format!(
                    "预设「{}」旋钮「{}」的目标参数 {}",
                    preset.id, knob.id, target.param
                ),
            )?;
            if let Some(object) = op.params.as_object_mut() {
                object.insert(target.param.clone(), mapped);
            }
        }
    }
    for op in &mut ops {
        if op.segment == "style" {
            clamp_params(&op.kind, &op.type_name, &mut op.params);
        }
    }
    Ok(ops)
}

fn parse_expand_args(
    preset: &StylePreset,
    args: &Value,
) -> Result<(f64, Map<String, Value>, bool)> {
    let strength = match args.get("strength") {
        None => 1.0,
        Some(v) => v.as_f64().ok_or_else(|| {
            preset_err(format!(
                "预设「{}」的 strength 必须是数字，得到 {v}",
                preset.id
            ))
        })?,
    };
    let knobs = match args.get("knobs") {
        None => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(other) => {
            return Err(preset_err(format!(
                "预设「{}」的 knobs 必须是对象（旋钮 id → 数值），得到 {other}",
                preset.id
            )));
        }
    };
    let include_correction = match args.get("include_correction") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(other) => {
            return Err(preset_err(format!(
                "预设「{}」的 include_correction 必须是布尔，得到 {other}",
                preset.id
            )));
        }
    };
    Ok((strength, knobs, include_correction))
}

fn preset_summary(preset: &StylePreset) -> Value {
    json!({
        "preset_id": preset.id,
        "name_zh": preset.name_zh,
        "name_en": preset.name_en,
        "status": preset.status,
        "tags": preset.tags,
        "suitable": preset.suitable,
        "caution": preset.caution,
        "description": preset.description,
        "correction_baseline": preset.correction.baseline,
        "correction_op_count": preset.correction.ops.len(),
        "style_op_count": preset.style_ops.len(),
        "knobs": preset.knobs.iter().map(|k| json!({
            "id": k.id, "label": k.label, "min": k.min, "max": k.max, "default": k.default,
        })).collect::<Vec<_>>(),
        "source": preset.source,
    })
}

pub(super) fn read_list_presets(_ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let library = load_preset_library()?;
    let tag = optional_str(args, "tag");
    let subject = optional_str(args, "subject");
    let status = optional_str(args, "status");
    let presets: Vec<Value> = library
        .presets
        .iter()
        .filter(|p| tag.as_deref().is_none_or(|t| p.tags.iter().any(|x| x == t)))
        .filter(|p| {
            subject
                .as_deref()
                .is_none_or(|s| p.suitable.iter().any(|x| x.contains(s)))
        })
        .filter(|p| status.as_deref().is_none_or(|s| p.status == s))
        .map(preset_summary)
        .collect();
    Ok(json!({
        "presets": presets,
        "count": presets.len(),
        "library_version": library.version,
        "library_source": library.source,
    }))
}

pub(super) fn read_get_preset(_ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let library = load_preset_library()?;
    let preset_id = require_str(args, "preset_id")?;
    let preset = find_preset(&library, &preset_id)?;
    let expanded = expand_preset(preset, 1.0, &Map::new(), true)?;
    Ok(json!({
        "preset": serde_json::to_value(preset).unwrap_or(Value::Null),
        "expanded_default": expanded,
    }))
}

const PREVIEW_SCALE_SENSITIVE_OPS: [&str; 3] = ["clarity", "texture", "glow"];

struct PreviewRender {
    /// 代理图长边上限（128–2048）。
    max_edge: u32,
    /// 输出编码。
    format: PreviewFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewFormat {
    /// PNG（无损；与 apply 后渲染逐像素比对时用它）。
    Png,
    /// JPEG（有损；base64 体积约为 PNG 的十分之一，默认）。
    Jpeg,
}

fn parse_preview_render(args: &Value) -> Result<Option<PreviewRender>> {
    let Some(render) = args.get("render") else {
        return Ok(None);
    };
    let Some(map) = render.as_object() else {
        return Err(preset_err(format!(
            "preview_preset 的 render 必须是对象（{{max_edge, format}}），得到 {render}"
        )));
    };
    for key in map.keys() {
        if key != "max_edge" && key != "format" {
            return Err(preset_err(format!(
                "preview_preset 的 render 不认键「{key}」；只认 max_edge / format"
            )));
        }
    }
    let max_edge = match map.get("max_edge") {
        None => 512,
        Some(value) => {
            let as_int = value.as_u64().or_else(|| {
                value.as_f64().and_then(|f| {
                    if f.is_finite() && f.fract() == 0.0 && f >= 0.0 {
                        Some(f as u64)
                    } else {
                        None
                    }
                })
            });
            let Some(edge) = as_int else {
                return Err(preset_err(format!(
                    "preview_preset 的 render.max_edge 必须是整数，得到 {value}"
                )));
            };
            if !(128..=2048).contains(&edge) {
                return Err(preset_err(format!(
                    "preview_preset 的 render.max_edge 必须在 [128, 2048] 内，得到 {edge}"
                )));
            }
            edge as u32
        }
    };
    let format = match map.get("format") {
        None => PreviewFormat::Jpeg,
        Some(Value::String(s)) if s == "png" => PreviewFormat::Png,
        Some(Value::String(s)) if s == "jpeg" => PreviewFormat::Jpeg,
        Some(other) => {
            return Err(preset_err(format!(
                "preview_preset 的 render.format 只收 png / jpeg，得到 {other}"
            )));
        }
    };
    Ok(Some(PreviewRender { max_edge, format }))
}

/// 盒式降采样（纯函数）：长边 ≤ max_edge 时原样返回（逐字节同一份，
pub fn box_downsample(
    pixels: &[u8],
    width: u32,
    height: u32,
    max_edge: u32,
) -> (Vec<u8>, u32, u32) {
    if width == 0 || height == 0 {
        return (Vec::new(), width, height);
    }
    let longest = width.max(height);
    if longest <= max_edge {
        return (pixels.to_vec(), width, height);
    }
    let scale = max_edge as f64 / longest as f64;
    let new_width = ((width as f64 * scale).round() as u32).max(1);
    let new_height = ((height as f64 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (new_width as usize) * (new_height as usize) * 4];
    for y in 0..new_height as usize {
        let y0 = y * height as usize / new_height as usize;
        let y1 = ((y + 1) * height as usize / new_height as usize).max(y0 + 1);
        for x in 0..new_width as usize {
            let x0 = x * width as usize / new_width as usize;
            let x1 = ((x + 1) * width as usize / new_width as usize).max(x0 + 1);
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let base = (sy * width as usize + sx) * 4;
                    for channel in 0..4 {
                        sum[channel] += pixels[base + channel] as u32;
                    }
                    count += 1;
                }
            }
            let base = (y * new_width as usize + x) * 4;
            for channel in 0..4 {
                out[base + channel] = (sum[channel] / count) as u8;
            }
        }
    }
    (out, new_width, new_height)
}

fn preview_scale_notes(ops: &[ExpandedOp]) -> String {
    let mut found: Vec<&str> = Vec::new();
    for op in ops {
        if PREVIEW_SCALE_SENSITIVE_OPS.contains(&op.type_name.as_str())
            && !found.contains(&op.type_name.as_str())
        {
            found.push(op.type_name.as_str());
        }
    }
    if found.is_empty() {
        String::new()
    } else {
        format!(
            "代理图按长边 ≤ max_edge 降采样后渲染：{} 在代理分辨率下效果与成品不同（像素半径/邻域阈值随分辨率变化），逐像素颜色操作与几何归一化的 vignette 不受影响。",
            found.join("、")
        )
    }
}

fn encode_jpeg(width: u32, height: u32, rgba8: &[u8]) -> Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for pixel in rgba8.chunks_exact(4) {
        let alpha = pixel[3] as u32;
        for value in &pixel[..3] {
            rgb.push(((*value as u32 * alpha + 255 * (255 - alpha)) / 255) as u8);
        }
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85)
        .encode(&rgb, width, height, image::ColorType::Rgb8.into())
        .map_err(|error| preset_err(format!("JPEG 编码失败：{error}")))?;
    Ok(buf.into_inner())
}

struct ProxyImage<'a> {
    /// 代理像素（显示编码 RGBA8）。
    pixels: &'a [u8],
    /// 代理宽。
    width: u32,
    /// 代理高。
    height: u32,
}

fn render_preview_in_temp_doc(
    ctx: &mut ToolContext<'_>,
    preset: &StylePreset,
    ops: &[ExpandedOp],
    temp_id: &str,
    proxy: &ProxyImage<'_>,
    render: &PreviewRender,
    source_background: Value,
) -> Result<Value> {
    let actor = ctx.actor.clone();
    let session = ctx.session.clone();
    let owner = ctx.owner;
    let role = ctx.role;
    ctx.workspace.create_document(
        crate::NewDocument::new(temp_id, proxy.width, proxy.height)
            .with_background(source_background),
        &actor,
        &session,
    )?;
    let mut temp_ctx =
        ToolContext::new(&mut *ctx.workspace, temp_id, actor, session).with_owner(owner);
    temp_ctx = temp_ctx.with_role(role);
    let base_layer_id = format!("layer_{}", yanshi_core::Ulid::new().encode());
    let hash = temp_ctx.workspace.put_blob(proxy.pixels)?;
    let object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
    let atoms = vec![
        super::tools_retouch::create_layer_atom(
            &temp_ctx,
            &base_layer_id,
            "预览底图",
            None,
            None,
            None,
        ),
        super::tools_retouch::raster_patch_atom(
            &temp_ctx,
            &object_id,
            &base_layer_id,
            &hash,
            proxy.pixels.len(),
            proxy.width,
            proxy.height,
        ),
    ];
    temp_ctx.commit_changeset(atoms, Changeset::new_id())?;
    let alive: BTreeMap<String, &yanshi_core::Object> = BTreeMap::new();
    let landed = land_expanded_ops(&mut temp_ctx, &base_layer_id, ops, &alive, &|_| {
        format!("preset:{}", preset.id)
    })?;
    let bbox = Bbox::new(0.0, 0.0, proxy.width as f64, proxy.height as f64);
    let (width, height, rendered) = temp_ctx.workspace.render_region_raw(temp_id, bbox)?;
    let (bytes, format_name) = match render.format {
        PreviewFormat::Png => (
            yanshi_render::png::encode_png(width, height, &rendered)
                .ok_or_else(|| preset_err("PNG 编码失败：渲染像素无法编码".to_owned()))?,
            "png",
        ),
        PreviewFormat::Jpeg => (encode_jpeg(width, height, &rendered)?, "jpeg"),
    };
    let applied = landed.created.len() + landed.updated.len() + landed.revived.len();
    Ok(json!({
        "image_base64": crate::base64::encode(&bytes),
        "image_width": width,
        "image_height": height,
        "image_format": format_name,
        "ops_applied": applied,
        "scale_notes": preview_scale_notes(ops),
    }))
}

fn with_delete_warnings(mut error: YanshiError, warnings: &[String]) -> YanshiError {
    if warnings.is_empty() {
        return error;
    }
    let detail = error.context.detail.clone().unwrap_or_default();
    let joined = warnings.join("；");
    error.context.detail = Some(if detail.is_empty() {
        joined
    } else {
        format!("{detail}；{joined}")
    });
    error
}

fn render_preview_image(
    ctx: &mut ToolContext<'_>,
    preset: &StylePreset,
    ops: &[ExpandedOp],
    layer_id: &str,
    render: &PreviewRender,
) -> Result<Value> {
    let state = document_state(ctx)?;
    if state.width == 0 || state.height == 0 {
        return Err(preset_err(format!(
            "源文档画布尺寸为 {}×{}，无法渲染预览",
            state.width, state.height
        )));
    }
    let bbox = Bbox::new(0.0, 0.0, state.width as f64, state.height as f64);
    let (src_width, src_height, source) = ctx
        .workspace
        .render_region_raw_layer(&ctx.doc_id, bbox, layer_id)
        .map_err(|error| {
            if error.code == ErrorCode::ReferenceNotFound {
                preset_err(format!(
                    "源图层 {layer_id} 渲染为空 ⇒ 它是空层或纯调整层，没有可预览的像素：{error}"
                ))
            } else {
                error
            }
        })?;
    let (pixels, width, height) = box_downsample(&source, src_width, src_height, render.max_edge);
    let proxy = ProxyImage {
        pixels: &pixels,
        width,
        height,
    };
    let temp_id = format!("preview_{}", yanshi_core::Ulid::new().encode());
    let outcome = render_preview_in_temp_doc(
        ctx,
        preset,
        ops,
        &temp_id,
        &proxy,
        render,
        state.background.clone(),
    );
    let mut warnings: Vec<String> = Vec::new();
    if let Err(error) = ctx.workspace.delete_document(&temp_id) {
        warnings.push(format!(
            "临时文档 {temp_id} 删除失败：{error}（残留文档需手动删除）"
        ));
    }
    let mut rendered = match outcome {
        Ok(rendered) => rendered,
        Err(error) => return Err(with_delete_warnings(error, &warnings)),
    };
    rendered["warnings"] = json!(warnings);
    Ok(rendered)
}

pub(super) fn read_preview_preset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let library = load_preset_library()?;
    let preset_id = require_str(args, "preset_id")?;
    let preset = find_preset(&library, &preset_id)?;
    let (strength, knobs, include_correction) = parse_expand_args(preset, args)?;
    let ops = expand_preset(preset, strength, &knobs, include_correction)?;
    for op in &ops {
        let kind = effect_kind_of(op)?;
        validate_effect(kind, &op.type_name, &op.params).map_err(|e| {
            preset_err(format!(
                "预设「{}」展开后的 {}（{}）参数非法：{}",
                preset.id,
                op.type_name,
                op.object_id,
                e.context.detail.clone().unwrap_or_default()
            ))
        })?;
    }
    let render = parse_preview_render(args)?;
    let mut response = json!({
        "preset_id": preset.id,
        "name_zh": preset.name_zh,
        "status": preset.status,
        "strength": strength,
        "include_correction": include_correction,
        "ops": ops,
        "op_count": ops.len(),
        "notes": "只展开不落成、不渲染；落成请用 apply_preset（同一展开口径）",
        "preset_notes": preset.notes,
    });
    if let Some(render) = render {
        let layer_id = match args.get("layer_id") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            _ => {
                return Err(preset_err(
                    "preview_preset 的 render 需要 layer_id（源图层）".to_owned(),
                ));
            }
        };
        let rendered = render_preview_image(ctx, preset, &ops, &layer_id, &render)?;
        for (key, value) in rendered.as_object().expect("渲染回执必须是对象") {
            response[key] = value.clone();
        }
        response["notes"] = json!(
            "只展开不落原文档；渲染走临时文档（已删除），见 image_base64；落成请用 apply_preset（同一展开口径）"
        );
    }
    Ok(response)
}

fn effect_kind_of(op: &ExpandedOp) -> Result<EffectKind> {
    match op.kind.as_str() {
        "adjustment" => Ok(EffectKind::Adjustment),
        "filter" => Ok(EffectKind::Filter),
        other => Err(preset_err(format!(
            "操作 {} 的 kind 非法：「{other}」",
            op.object_id
        ))),
    }
}

pub(super) struct LandedOps {
    /// 新建的对象 id。
    pub created: Vec<String>,
    /// 走更新路径的对象 id。
    pub updated: Vec<String>,
    /// 走期 1 E-b 复活支路的对象 id（不许混进 created 冒充新建）。
    pub revived: Vec<String>,
    /// 最后一笔的工具回执；展开为空时为 None（apply 侧此时 expect 失败，
    pub last: Option<Value>,
}

pub(super) fn land_expanded_ops(
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    ops: &[ExpandedOp],
    alive: &BTreeMap<String, &yanshi_core::Object>,
    namer: &dyn Fn(&ExpandedOp) -> String,
) -> Result<LandedOps> {
    let mut created: Vec<String> = Vec::new();
    let mut updated: Vec<String> = Vec::new();
    let mut revived: Vec<String> = Vec::new();
    let mut last: Option<Value> = None;
    for op in ops {
        let kind = effect_kind_of(op)?;
        let value = if alive.contains_key(&op.object_id) {
            let result = write_update_effect(
                ctx,
                &json!({
                    "object_id": op.object_id,
                    "params": op.params,
                    "opacity": 1.0,
                }),
                kind,
            )?;
            updated.push(op.object_id.clone());
            result
        } else {
            let result = write_add_effect(
                ctx,
                &json!({
                    "layer_id": layer_id,
                    kind.key(): op.type_name,
                    "params": op.params,
                    "object_id": op.object_id,
                    "name": namer(op),
                    "opacity": 1.0,
                }),
                kind,
            )?;
            if result["revived"] == json!(true) {
                revived.push(op.object_id.clone());
            } else {
                created.push(op.object_id.clone());
            }
            result
        };
        last = Some(value);
    }
    Ok(LandedOps {
        created,
        updated,
        revived,
        last,
    })
}

pub(super) fn write_apply_preset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let library = load_preset_library()?;
    let preset_id = require_str(args, "preset_id")?;
    let layer_id = require_str(args, "layer_id")?;
    let preset = find_preset(&library, &preset_id)?;
    let (strength, knobs, include_correction) = parse_expand_args(preset, args)?;
    let ops = expand_preset(preset, strength, &knobs, include_correction)?;

    let state = document_state(ctx)?;
    if !state.layers.contains_key(&layer_id) {
        return Err(crate::tools::err_detail!(
            ReferenceNotFound,
            format!("图层 {layer_id} 不存在")
        )
        .with_layer(layer_id.clone()));
    }
    let alive: BTreeMap<String, &yanshi_core::Object> = state
        .alive_objects()
        .into_iter()
        .map(|object| (object.id.clone(), object))
        .collect();
    let tombstoned: BTreeMap<String, &yanshi_core::Object> = state
        .objects
        .values()
        .filter(|object| object.is_deleted())
        .map(|object| (object.id.clone(), object))
        .collect();
    for op in &ops {
        let kind = effect_kind_of(op)?;
        validate_effect(kind, &op.type_name, &op.params).map_err(|e| {
            preset_err(format!(
                "预设「{}」的 {}（{}）参数非法：{}",
                preset.id,
                op.type_name,
                op.object_id,
                e.context.detail.clone().unwrap_or_default()
            ))
        })?;
        if let Some(existing) = tombstoned.get(&op.object_id) {
            if existing.layer_id != layer_id && state.layer_alive(&existing.layer_id) {
                return Err(preset_err(format!(
                    "对象 {} 已被删除且属于图层 {}（它还在），与预设要落的图层 {layer_id} 不一致，拒绝复活；请先 restore_object 恢复后移层，或换图层/文档",
                    op.object_id, existing.layer_id
                )));
            }
        }
        if let Some(existing) = alive
            .get(&op.object_id)
            .or_else(|| tombstoned.get(&op.object_id))
        {
            let want_type = match kind {
                EffectKind::Adjustment => ObjectType::Adjustment,
                EffectKind::Filter => ObjectType::Filter,
            };
            if existing.object_type != want_type {
                return Err(preset_err(format!(
                    "对象 {} 已存在但不是{}对象（实际 {:?}），拒绝覆盖；请换图层/文档或先删除该对象",
                    op.object_id,
                    kind.object_type(),
                    existing.object_type
                )));
            }
            let existing_name = existing
                .data
                .get(kind.key())
                .and_then(Value::as_str)
                .unwrap_or_default();
            if existing_name != op.type_name {
                return Err(preset_err(format!(
                    "对象 {} 已存在但效果是「{existing_name}」，与预设「{}」要落的「{}」不一致，拒绝覆盖",
                    op.object_id, preset.id, op.type_name
                )));
            }
        }
    }

    let landed = land_expanded_ops(ctx, &layer_id, &ops, &alive, &|_| {
        format!("preset:{}", preset.id)
    })?;
    let LandedOps {
        created,
        updated,
        revived,
        last,
    } = landed;
    let mut value = last.expect("展开至少含风格段一笔，不会为空");
    value["preset_id"] = json!(preset.id);
    value["strength"] = json!(strength);
    value["include_correction"] = json!(include_correction);
    value["created_object_ids"] = json!(created);
    value["updated_object_ids"] = json!(updated);
    value["revived_object_ids"] = json!(revived);
    value["revived"] = json!(revived.len());
    value["created"] = json!(created.len());
    value["updated"] = json!(updated.len());
    value["op_count"] = json!(ops.len());
    Ok(value)
}

#[cfg(test)]
#[path = "presets_tests.rs"]
mod preset_expander_tests;
