//! **滤镜/效果的参数校验**（`validate_effect` 及其辅助）。

use super::*;

pub(super) fn validate_effect(kind: EffectKind, name: &str, params: &Value) -> Result<()> {
    let aliased = kind == EffectKind::Filter && matches!(name, "emboss" | "impasto");
    let aliased = aliased || (kind == EffectKind::Adjustment && name == "vibrance_natural");
    if !kind.supported().contains(&name) && !aliased {
        crate::tools::bail_invalid!(
            "内核未实现该{}：{name}；支持 {}",
            match kind {
                EffectKind::Adjustment => "调整类型",
                EffectKind::Filter => "滤镜",
            },
            kind.supported().join(" / ")
        );
    }
    let Some(object) = params.as_object() else {
        if params.is_null() {
            return Ok(());
        }
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "params 必须是 JSON 对象"
        ));
    };
    let number = |key: &str| object.get(key).and_then(Value::as_f64);
    let name = match name {
        "vibrance_natural" => "vibrance".to_owned(),
        other => other.to_owned(),
    };
    let checks: &[(&str, f64, f64)] = match (kind, name.as_str()) {
        (EffectKind::Adjustment, "brightness_contrast") => {
            &[("brightness", -1.0, 1.0), ("contrast", 0.0, 8.0)]
        }
        (EffectKind::Adjustment, "saturation") => &[("amount", 0.0, 8.0)],
        (EffectKind::Adjustment, "invert") => &[],
        (EffectKind::Adjustment, "posterize") => &[("levels", 2.0, 64.0)],
        (EffectKind::Adjustment, "red_eye") => &[("strength", 0.0, 1.0), ("threshold", 0.5, 10.0)],
        (EffectKind::Adjustment, "vibrance") => &[("amount", 0.0, 2.0)],
        (EffectKind::Adjustment, "color_balance") => &[("amount", 0.0, 1.0)],
        (EffectKind::Adjustment, "split_toning") => &[("balance", -1.0, 1.0), ("amount", 0.0, 1.0)],
        (EffectKind::Adjustment, "denoise") => &[
            ("luminance", 0.0, 1.0),
            ("detail", 0.0, 1.0),
            ("color", 0.0, 1.0),
        ],
        (EffectKind::Adjustment, "lens") => &[
            ("k1", -1.0, 1.0),
            ("k2", -1.0, 1.0),
            ("tca_r", 0.9, 1.1),
            ("tca_b", 0.9, 1.1),
            ("vignette_strength", 0.0, 1.0),
        ],
        (EffectKind::Adjustment, "perspective") => &[("k1", -1.0, 1.0), ("k2", -1.0, 1.0)],
        (EffectKind::Adjustment, "levels") => &[
            ("black", 0.0, 1.0),
            ("white", 0.0, 1.0),
            ("gamma", 0.01, 10.0),
        ],
        (EffectKind::Adjustment, "exposure") => &[("ev", -10.0, 10.0)],
        (EffectKind::Adjustment, "white_balance") => {
            &[("temperature", -1.0, 1.0), ("tint", -1.0, 1.0)]
        }
        (EffectKind::Adjustment, "shadows_highlights") => {
            &[("shadows", -1.0, 1.0), ("highlights", -1.0, 1.0)]
        }
        (EffectKind::Adjustment, "dehaze") => &[("amount", -1.0, 1.0)],
        (EffectKind::Adjustment, "clarity") => &[("amount", -1.0, 1.0)],
        (EffectKind::Adjustment, "texture") => &[("amount", -1.0, 1.0)],
        (EffectKind::Adjustment, "curves") => &[],
        (EffectKind::Adjustment, "hsl") => &[
            ("hue", -360.0, 360.0),
            ("saturation", 0.0, 8.0),
            ("lightness", -1.0, 1.0),
        ],
        (EffectKind::Filter, "box_blur") => &[("radius", 1.0, 128.0), ("passes", 1.0, 8.0)],
        (EffectKind::Filter, "gaussian_blur") => &[("sigma", 0.05, 128.0)],
        (EffectKind::Filter, "motion_blur") => &[
            ("angle", -360.0, 360.0),
            ("distance", 0.0, 512.0),
            ("samples", 2.0, 64.0),
        ],
        (EffectKind::Filter, "sharpen") => &[("amount", 0.0, 5.0), ("radius", 1.0, 8.0)],
        (EffectKind::Filter, "noise") => &[("amount", 0.0, 1.0), ("seed", 0.0, u64::MAX as f64)],
        (EffectKind::Filter, "clarity") => &[("amount", 0.0, 2.0), ("radius", 2.0, 64.0)],
        (EffectKind::Filter, "dehaze") => &[("omega", 0.0, 1.0), ("floor", 0.02, 0.8)],
        (EffectKind::Filter, "film_grain") => &[("amount", 0.0, 1.0), ("size", 1.0, 8.0)],
        (EffectKind::Filter, "glow") => &[
            ("threshold", 0.0, 1.0),
            ("radius", 1.0, 64.0),
            ("intensity", 0.0, 4.0),
        ],
        (EffectKind::Filter, "vignette") => &[
            ("strength", 0.0, 1.0),
            ("radius", 0.0, 2.0),
            ("softness", 0.02, 2.0),
        ],
        (EffectKind::Filter, "brightness_contrast") => {
            &[("brightness", -1.0, 1.0), ("contrast", 0.0, 8.0)]
        }
        (EffectKind::Filter, "saturation") => &[("amount", 0.0, 8.0)],
        (EffectKind::Filter, "invert") => &[],
        _ => &[],
    };
    for (key, low, high) in checks {
        if let Some(value) = number(key) {
            if !(*low..=*high).contains(&value) {
                crate::tools::bail_invalid!(
                    "{name} 的 {key} 必须在 [{low}, {high}] 内，得到 {value}"
                );
            }
        }
    }
    if !checks.is_empty() {
        const NON_NUMERIC: &[&str] = &[
            "adjust",
            "air",
            "angle",
            "auto_crop",
            "balance",
            "channel",
            "color",
            "constants",
            "detail",
            "highlights",
            "hue",
            "levels",
            "matrix",
            "midtones",
            "omega",
            "path",
            "points",
            "quad",
            "ranges",
            "samples",
            "seed",
            "shadows",
            "size",
            "stops",
            "table",
            "tca_b",
            "tca_r",
            "tint",
            "weights",
        ];
        let extra: &[&str] = NON_NUMERIC;
        for key in object.keys() {
            let known = checks.iter().any(|(k, _, _)| k == key) || extra.contains(&key.as_str());
            if !known {
                let mut allowed: Vec<&str> = checks.iter().map(|(k, _, _)| *k).collect();
                allowed.sort_unstable();
                crate::tools::bail_invalid!("{name} 不认识参数 `{key}`（**不会静默忽略**）⇒ 数值键：{}；另有若干数组类键（如 air／points／matrix／weights）按各自说明使用", allowed.join(" / ") );
            }
        }
    }
    if name == "levels" {
        if let Some(channel) = object.get("channel").and_then(Value::as_str) {
            if !["rgb", "r", "g", "b"].contains(&channel) {
                crate::tools::bail_invalid!("levels 的 channel 只能是 rgb/r/g/b，得到 {channel}");
            }
        }
        if let (Some(black), Some(white)) = (number("black"), number("white")) {
            if black >= white {
                crate::tools::bail_invalid!("levels 需要 black < white，得到 {black} / {white}");
            }
        }
    }
    if name == "dehaze" && kind == EffectKind::Filter {
        let air = object.get("air").ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                "dehaze 需要 air: [r,g,b]（可用 estimate_dehaze 估计）"
            )
        })?;
        let Some(array) = air.as_array() else {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "dehaze 的 air 必须是 [r,g,b]"
            ));
        };
        if array.len() != 3 {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "dehaze 的 air 必须是三个分量"
            ));
        }
        for component in array {
            let Some(value) = component.as_f64() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "dehaze 的 air 分量必须是数字"
                ));
            };
            if !(0.0..=1.0).contains(&value) {
                crate::tools::bail_invalid!("dehaze 的 air 分量必须在 [0, 1] 内，得到 {value}");
            }
        }
    }
    if kind == EffectKind::Filter && matches!(name.as_str(), "relief" | "emboss" | "impasto") {
        if let Some(value) = object.get("height_source") {
            let ok = value
                .as_str()
                .is_some_and(|text| matches!(text, "alpha" | "luminance"));
            if !ok {
                crate::tools::bail_invalid!(
                    "relief 的 height_source 只能是 alpha/luminance，得到 {value}"
                );
            }
        }
    }
    if name == "color_balance" || name == "split_toning" {
        let bands: &[&str] = if name == "color_balance" {
            &["shadows", "midtones", "highlights"]
        } else {
            &["shadows", "highlights"]
        };
        for key in bands {
            let key = *key;
            let Some(value) = object.get(key) else {
                continue;
            };
            let Some(array) = value.as_array() else {
                crate::tools::bail_invalid!("{name} 的 {key} 必须是 [r,g,b]");
            };
            if array.len() != 3 {
                crate::tools::bail_invalid!("{name} 的 {key} 必须是三个分量");
            }
            for component in array {
                let Some(value) = component.as_f64() else {
                    crate::tools::bail_invalid!("{name} 的 {key} 分量必须是数字");
                };
                if !(-1.0..=1.0).contains(&value) {
                    crate::tools::bail_invalid!(
                        "{name} 的 {key} 分量必须在 [-1, 1] 内，得到 {value}"
                    );
                }
            }
        }
    }
    if name == "lens" || name == "perspective" {
        if let Some(value) = object.get("auto_crop") {
            if !value.is_boolean() {
                crate::tools::bail_invalid!("{name} 的 auto_crop 必须是布尔，得到 {value}");
            }
        }
    }
    if name == "perspective" {
        let quad = object.get("quad").ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, "perspective 需要 quad: [[x,y]×4]")
        })?;
        let points = quad.as_array().ok_or_else(|| {
            crate::tools::err_detail!(InvalidArgument, "perspective 的 quad 必须是 4 个 [x,y]")
        })?;
        if points.len() != 4 {
            crate::tools::bail_invalid!("perspective 的 quad 必须有 4 个点，得到 {}", points.len());
        }
        let mut coords = [[0.0f64; 2]; 4];
        for (i, point) in points.iter().enumerate() {
            let pair = point
                .as_array()
                .filter(|array| array.len() == 2)
                .ok_or_else(|| {
                    crate::tools::err_detail!(
                        InvalidArgument,
                        format!("perspective 的 quad[{i}] 必须是 [x,y]")
                    )
                })?;
            for (j, value) in pair.iter().enumerate() {
                coords[i][j] = value.as_f64().ok_or_else(|| {
                    crate::tools::err_detail!(
                        InvalidArgument,
                        format!("perspective 的 quad[{i}][{j}] 必须是数字")
                    )
                })?;
            }
        }
        let mut sign = 0.0f64;
        for i in 0..4 {
            let (a, b, c) = (coords[i], coords[(i + 1) % 4], coords[(i + 2) % 4]);
            let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
            if cross.abs() < 1e-9 {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "perspective 的四边形必须严格凸（共线顶点不接受）"
                ));
            }
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "perspective 的四边形必须凸（检测到凹顶点）"
                ));
            }
        }
    }
    if name == "curves" {
        if let Some(channel) = object.get("channel").and_then(Value::as_str) {
            if !["rgb", "r", "g", "b", "l", "h", "s"].contains(&channel) {
                crate::tools::bail_invalid!(
                    "curves 的 channel 只能是 rgb/r/g/b/l/h/s，得到 {channel}"
                );
            }
        }
        if let Some(points) = object.get("points") {
            let Some(points) = points.as_array() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "curves 的 points 必须是 [[x,y], ...] 数组"
                ));
            };
            if points.len() < 2 {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "curves 至少需要两个控制点"
                ));
            }
            for point in points {
                let Some(pair) = point.as_array() else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "curves 的控制点必须是 [x,y]"
                    ));
                };
                if pair.len() != 2 {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "curves 的控制点必须是 [x,y]"
                    ));
                }
                for value in pair {
                    let Some(value) = value.as_f64() else {
                        return Err(crate::tools::err_detail!(
                            InvalidArgument,
                            "curves 控制点必须是数字"
                        ));
                    };
                    if !(0.0..=1.0).contains(&value) {
                        crate::tools::bail_invalid!(
                            "curves 控制点必须在 [0,1] 归一化空间，得到 {value}"
                        );
                    }
                }
            }
        }
    }
    if name == "black_and_white" {
        if let Some(weights) = object.get("weights") {
            let Some(array) = weights.as_array().filter(|array| array.len() == 3) else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "black_and_white 的 weights 必须是三个分量"
                ));
            };
            for component in array {
                let Some(value) = component.as_f64() else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "black_and_white 的 weights 分量必须是数字"
                    ));
                };
                if !value.is_finite() {
                    crate::tools::bail_invalid!(
                        "black_and_white 的 weights 分量必须是有限数，得到 {value}"
                    );
                }
            }
        }
        if let Some(amount) = object.get("amount") {
            let Some(value) = amount.as_f64() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "black_and_white 的 amount 必须是数字"
                ));
            };
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                crate::tools::bail_invalid!(
                    "black_and_white 的 amount 必须在 [0,1] 内，得到 {value}"
                );
            }
        }
        if let Some(tint) = object.get("tint") {
            let Some(array) = tint.as_array().filter(|array| array.len() == 3) else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "black_and_white 的 tint 必须是 [r,g,b]"
                ));
            };
            for component in array {
                let Some(value) = component.as_f64() else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "black_and_white 的 tint 分量必须是数字"
                    ));
                };
                if !(0.0..=1.0).contains(&value) {
                    crate::tools::bail_invalid!(
                        "black_and_white 的 tint 分量必须在 [0,1] 内，得到 {value}"
                    );
                }
            }
        }
        if let Some(ranges) = object.get("ranges") {
            let Some(ranges_obj) = ranges.as_object() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "black_and_white 的 ranges 必须是对象"
                ));
            };
            for (range_name, range_value) in ranges_obj {
                if !yanshi_render::filter::HSL_RANGE_NAMES.contains(&range_name.as_str()) {
                    crate::tools::bail_invalid!(
                        "black_and_white 的 ranges 档名「{range_name}」不认识；可用：{}",
                        yanshi_render::filter::HSL_RANGE_NAMES.join(" / ")
                    );
                }
                let Some(number) = range_value.as_f64() else {
                    crate::tools::bail_invalid!(
                        "black_and_white 的 ranges.{range_name} 必须是数字"
                    );
                };
                if !number.is_finite() || !(0.0..=2.0).contains(&number) {
                    crate::tools::bail_invalid!(
                        "black_and_white 的 ranges.{range_name} 必须在 [0, 2] 内，得到 {number}"
                    );
                }
            }
        }
    }
    if name == "hsl" {
        if let Some(ranges) = object.get("ranges") {
            let Some(ranges_obj) = ranges.as_object() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "hsl 的 ranges 必须是对象"
                ));
            };
            for (range_name, range_value) in ranges_obj {
                if !yanshi_render::filter::HSL_RANGE_NAMES.contains(&range_name.as_str()) {
                    crate::tools::bail_invalid!(
                        "hsl 的 ranges 档名「{range_name}」不认识；可用：{}",
                        yanshi_render::filter::HSL_RANGE_NAMES.join(" / ")
                    );
                }
                let Some(range_obj) = range_value.as_object() else {
                    crate::tools::bail_invalid!("hsl 的 ranges.{range_name} 必须是对象");
                };
                for (key, value) in range_obj {
                    let domain = match key.as_str() {
                        "hue" => (-180.0, 180.0),
                        "saturation" | "lightness" => (-100.0, 100.0),
                        other => {
                            crate::tools::bail_invalid!("hsl 的 ranges.{range_name} 有未知键「{other}」；只收 hue / saturation / lightness" );
                        }
                    };
                    let Some(number) = value.as_f64() else {
                        crate::tools::bail_invalid!("hsl 的 ranges.{range_name}.{key} 必须是数字");
                    };
                    if !number.is_finite() || !(domain.0..=domain.1).contains(&number) {
                        crate::tools::bail_invalid!(
                            "hsl 的 ranges.{range_name}.{key} 必须在 [{}, {}] 内，得到 {number}",
                            domain.0,
                            domain.1
                        );
                    }
                }
            }
        }
    }
    if name == "channel_mixer" {
        if let Some(matrix) = object.get("matrix") {
            let Some(rows) = matrix.as_array().filter(|array| array.len() == 3) else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "channel_mixer 的 matrix 必须是 3×3"
                ));
            };
            for row in rows {
                let Some(columns) = row.as_array().filter(|array| array.len() == 3) else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "channel_mixer 的 matrix 必须是 3×3"
                    ));
                };
                for value in columns {
                    let Some(number) = value.as_f64() else {
                        return Err(crate::tools::err_detail!(
                            InvalidArgument,
                            "channel_mixer 的 matrix 必须是数字"
                        ));
                    };
                    if !number.is_finite() {
                        crate::tools::bail_invalid!(
                            "channel_mixer 的 matrix 必须是有限数，得到 {number}"
                        );
                    }
                }
            }
        }
        if let Some(constants) = object.get("constants") {
            let Some(array) = constants.as_array().filter(|array| array.len() == 3) else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "channel_mixer 的 constants 必须是三个分量"
                ));
            };
            for component in array {
                let Some(value) = component.as_f64() else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "channel_mixer 的 constants 分量必须是数字"
                    ));
                };
                if !value.is_finite() {
                    crate::tools::bail_invalid!(
                        "channel_mixer 的 constants 分量必须是有限数，得到 {value}"
                    );
                }
            }
        }
    }
    if name == "calibrate_primaries" {
        for key in [
            "red_hue",
            "red_sat",
            "green_hue",
            "green_sat",
            "blue_hue",
            "blue_sat",
        ] {
            if let Some(value) = object.get(key) {
                let Some(number) = value.as_f64() else {
                    crate::tools::bail_invalid!("calibrate_primaries 的 {key} 必须是数字");
                };
                if !number.is_finite() || !(-100.0..=100.0).contains(&number) {
                    crate::tools::bail_invalid!(
                        "calibrate_primaries 的 {key} 必须在 [-100, 100] 之间，得到 {number}"
                    );
                }
            }
        }
    }
    if name == "gradient_map" {
        if let Some(stops) = object.get("stops") {
            let Some(array) = stops.as_array() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "gradient_map 的 stops 必须是 [[位置,[r,g,b]],...] 数组"
                ));
            };
            if array.len() < 2 {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "gradient_map 的 stops 至少需要两个色标"
                ));
            }
            for stop in array {
                let Some(pair) = stop.as_array().filter(|pair| pair.len() == 2) else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "gradient_map 的色标必须是 [位置, [r,g,b]]"
                    ));
                };
                let Some(pos) = pair[0].as_f64() else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "gradient_map 色标位置必须是数字"
                    ));
                };
                if !(0.0..=1.0).contains(&pos) {
                    crate::tools::bail_invalid!("gradient_map 色标位置必须在 [0,1] 内，得到 {pos}");
                }
                let Some(color) = pair[1].as_array().filter(|color| color.len() == 3) else {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "gradient_map 色标颜色必须是 [r,g,b]"
                    ));
                };
                for component in color {
                    let Some(value) = component.as_f64() else {
                        return Err(crate::tools::err_detail!(
                            InvalidArgument,
                            "gradient_map 色标颜色分量必须是数字"
                        ));
                    };
                    if !(0.0..=1.0).contains(&value) {
                        crate::tools::bail_invalid!(
                            "gradient_map 色标颜色分量必须在 [0,1] 内，得到 {value}"
                        );
                    }
                }
            }
        }
    }
    if name == "selective_color" {
        if let Some(adjust) = object.get("adjust") {
            let Some(map) = adjust.as_object() else {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "selective_color 的 adjust 必须是对象"
                ));
            };
            for (key, value) in map {
                if !yanshi_render::SELECTIVE_COLOR_RANGES.contains(&key.as_str()) {
                    crate::tools::bail_invalid!(
                        "selective_color 的 adjust 未知色类 {key}；可选 {}",
                        yanshi_render::SELECTIVE_COLOR_RANGES.join(" / ")
                    );
                }
                let Some(array) = value.as_array().filter(|array| array.len() == 4) else {
                    crate::tools::bail_invalid!(
                        "selective_color 的 {key} 必须是 [c,m,y,k] 四个分量"
                    );
                };
                for component in array {
                    let Some(offset) = component.as_f64() else {
                        crate::tools::bail_invalid!("selective_color 的 {key} 分量必须是数字");
                    };
                    if !(-1.0..=1.0).contains(&offset) {
                        crate::tools::bail_invalid!(
                            "selective_color 的 {key} 分量必须在 [-1,1] 内，得到 {offset}"
                        );
                    }
                }
            }
        }
    }
    if name == "color_lut" {
        let has_path = object.get("path").and_then(Value::as_str).is_some();
        let size = object.get("size").and_then(Value::as_u64);
        let table = object.get("table").and_then(Value::as_array);
        match (size, table) {
            (Some(size), Some(table)) => {
                if !(2..=64).contains(&size) {
                    crate::tools::bail_invalid!("color_lut 的 size 必须在 [2,64] 内，得到 {size}");
                }
                let expected = (size as usize).pow(3) * 3;
                if table.len() != expected {
                    crate::tools::bail_invalid!(
                        "color_lut 的 table 长度应为 {expected}（size³×3），得到 {}",
                        table.len()
                    );
                }
                for component in table {
                    let Some(value) = component.as_f64() else {
                        return Err(crate::tools::err_detail!(
                            InvalidArgument,
                            "color_lut 的 table 分量必须是数字"
                        ));
                    };
                    if !(0.0..=1.0).contains(&value) {
                        crate::tools::bail_invalid!(
                            "color_lut 的 table 分量必须在 [0,1] 内，得到 {value}"
                        );
                    }
                }
            }
            (None, None) => {
                if !has_path {
                    return Err(crate::tools::err_detail!(
                        InvalidArgument,
                        "color_lut 需要 path（.cube 文件）或直接给 size + table"
                    ));
                }
            }
            _ => {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "color_lut 的 size 与 table 必须成对出现"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod presence_validation_tests {
    use super::super::EffectKind;
    use super::validate_effect;
    use serde_json::json;

    #[test]
    fn presence_adjustments_pass_server_validation() {
        for name in ["dehaze", "clarity", "texture"] {
            assert!(
                validate_effect(EffectKind::Adjustment, name, &json!({"amount": 0.5})).is_ok(),
                "{name} amount=0.5 应通过服务端校验"
            );
            assert!(
                validate_effect(EffectKind::Adjustment, name, &json!({"amount": -1.0})).is_ok(),
                "{name} amount=-1 应通过（边界）"
            );
            assert!(
                validate_effect(EffectKind::Adjustment, name, &json!({"amount": 1.5})).is_err(),
                "{name} amount=1.5 应被服务端拒绝"
            );
        }
    }

    #[test]
    fn black_and_white_amount_is_validated_in_zero_to_one() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722], "amount": 0.5})
            )
            .is_ok(),
            "amount=0.5 应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722]})
            )
            .is_ok(),
            "无 amount 键（老文档 = 1.0）应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722], "amount": 1.5})
            )
            .is_err(),
            "amount=1.5 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722], "amount": "half"})
            )
            .is_err(),
            "amount 非数字应被拒绝"
        );
    }

    #[test]
    fn bw_ranges_unknown_key_rejected() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"rose": 1.0}})
            )
            .is_err(),
            "未知档名 rose 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": "high"}})
            )
            .is_err(),
            "非数字档值应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": 2.5}})
            )
            .is_err(),
            "档值 2.5 超出 [0,2] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": -0.5}})
            )
            .is_err(),
            "档值 -0.5 超出 [0,2] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": 1.5, "greens": 0.5}})
            )
            .is_ok(),
            "合法 ranges 应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": 2.0}})
            )
            .is_ok(),
            "边界值 2.0 应通过"
        );
    }

    #[test]
    fn hsl_ranges_unknown_key_rejected() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"rose": {"saturation": 10}}})
            )
            .is_err(),
            "未知档名 rose 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"reds": {"sat": 10}}})
            )
            .is_err(),
            "未知键 sat 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"reds": {"saturation": 150}}})
            )
            .is_err(),
            "饱和度 150 超出 [-100,100] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"reds": {"saturation": 50}}})
            )
            .is_ok(),
            "合法 ranges 应通过"
        );
    }

    #[test]
    fn hsl_scalar_bounds_align_with_renderer() {
        for (params, what) in [
            (json!({"hue": 270.0}), "hue 270 应通过（渲染器钳 ±360）"),
            (json!({"hue": -360.0}), "hue -360 应通过（边界）"),
            (
                json!({"saturation": 6.0}),
                "saturation 6 应通过（渲染器钳 0..8）",
            ),
            (json!({"saturation": 8.0}), "saturation 8 应通过（边界）"),
            (
                json!({"lightness": 1.0}),
                "lightness 1 应通过（边界，未动）",
            ),
        ] {
            assert!(
                validate_effect(EffectKind::Adjustment, "hsl", &params).is_ok(),
                "{what}"
            );
        }
        for (params, what) in [
            (json!({"hue": 361.0}), "hue 361 应被拒绝"),
            (json!({"saturation": 8.1}), "saturation 8.1 应被拒绝"),
            (json!({"saturation": -0.1}), "saturation -0.1 应被拒绝"),
            (json!({"lightness": 1.1}), "lightness 1.1 应被拒绝"),
        ] {
            assert!(
                validate_effect(EffectKind::Adjustment, "hsl", &params).is_err(),
                "{what}"
            );
        }
    }

    #[test]
    fn adjustment_dehaze_does_not_require_air_but_filter_dehaze_does() {
        assert!(
            validate_effect(EffectKind::Adjustment, "dehaze", &json!({"amount": 0.5})).is_ok(),
            "调整版 dehaze 不应要求 air"
        );
        assert!(
            validate_effect(EffectKind::Filter, "dehaze", &json!({})).is_err(),
            "滤镜版 dehaze 仍应要求 air"
        );
        assert!(
            validate_effect(
                EffectKind::Filter,
                "dehaze",
                &json!({"air": [0.85, 0.88, 0.9]})
            )
            .is_ok(),
            "滤镜版 dehaze 给了 air 应通过"
        );
    }

    #[test]
    fn calibrate_primaries_params_are_validated_in_minus_100_to_100() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"red_hue": 25.0, "blue_hue": -100.0})
            )
            .is_ok(),
            "合法参数应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"red_sat": 100.0, "green_sat": -100.0})
            )
            .is_ok(),
            "边界 ±100 应通过"
        );
        assert!(
            validate_effect(EffectKind::Adjustment, "calibrate_primaries", &json!({})).is_ok(),
            "无参数（全缺省 0）应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"blue_hue": 100.5})
            )
            .is_err(),
            "blue_hue=100.5 超出 [-100,100] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"red_sat": "high"})
            )
            .is_err(),
            "red_sat 非数字应被拒绝"
        );
    }

    #[test]
    fn relief_height_source_validation() {
        for name in ["relief", "emboss", "impasto"] {
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({})).is_ok(),
                "{name} 缺省 height_source 应放行"
            );
            assert!(
                validate_effect(
                    EffectKind::Filter,
                    name,
                    &json!({"height_source": "luminance"})
                )
                .is_ok(),
                "{name} height_source=luminance 应放行"
            );
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({"height_source": "alpha"}))
                    .is_ok(),
                "{name} height_source=alpha 应放行"
            );
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({"height_source": "depth"}))
                    .is_err(),
                "{name} height_source=depth 必须报错，不许静默回落"
            );
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({"height_source": 1})).is_err(),
                "{name} 非字符串 height_source 必须报错"
            );
        }
    }
}
