use super::*;

fn builtin() -> PresetLibrary {
    load_preset_library().expect("内置预设库必须能加载")
}

#[test]
fn builtin_library_has_22_unique_presets() {
    let library = builtin();
    assert_eq!(library.presets.len(), 22, "内置首批预设必须是 22 套");
    let mut ids: Vec<&str> = library.presets.iter().map(|p| p.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 22, "预设 id 必须唯一");
    for preset in &library.presets {
        assert_eq!(preset.knobs.len(), 2, "预设 {} 必须有 2 个旋钮", preset.id);
        assert!(
            !preset.style_ops.is_empty(),
            "预设 {} 风格段不能为空",
            preset.id
        );
    }
}

#[test]
fn every_preset_expands_and_passes_validate_effect() {
    let library = builtin();
    for preset in &library.presets {
        for strength in [0.0, 0.5, 1.0] {
            let ops = expand_preset(preset, strength, &Map::new(), true).unwrap_or_else(|e| {
                panic!("预设 {} strength {strength} 展开失败：{e:?}", preset.id)
            });
            assert_eq!(
                ops.len(),
                preset.correction.ops.len() + preset.style_ops.len(),
                "预设 {} 展开笔数必须等于修正段+风格段",
                preset.id
            );
            for op in &ops {
                let kind = effect_kind_of(op).unwrap();
                validate_effect(kind, &op.type_name, &op.params).unwrap_or_else(|e| {
                    panic!(
                        "预设 {} 的 {}（{}）在 strength {strength} 下参数非法：{e:?}",
                        preset.id, op.type_name, op.object_id
                    )
                });
            }
        }
    }
}

#[test]
fn clamp_params_hsl_keeps_renderer_domain() {
    let mut params = json!({"hue": 270.0, "saturation": 6.0, "lightness": 0.5});
    clamp_params("adjustment", "hsl", &mut params);
    assert_eq!(params["hue"].as_f64(), Some(270.0), "hue 270 不应被钳制");
    assert_eq!(
        params["saturation"].as_f64(),
        Some(6.0),
        "saturation 6 不应被钳制"
    );
    let mut over = json!({"hue": 400.0, "saturation": 9.0});
    clamp_params("adjustment", "hsl", &mut over);
    assert_eq!(over["hue"].as_f64(), Some(360.0), "hue 400 应钳到 360");
    assert_eq!(
        over["saturation"].as_f64(),
        Some(8.0),
        "saturation 9 应钳到 8"
    );
}

/// 数值感知的深比较：JSON 里 `0` 与 `0.0` 是不同表示但同一个数，
fn assert_json_number_eq(actual: &Value, expected: &Value, what: &str) {
    match (actual, expected) {
        (Value::Number(a), Value::Number(e)) => {
            assert_eq!(a.as_f64(), e.as_f64(), "{what}：数字必须相等（{a} vs {e}）");
        }
        (Value::Array(a), Value::Array(e)) => {
            assert_eq!(a.len(), e.len(), "{what}：数组长度必须一致");
            for (i, (av, ev)) in a.iter().zip(e.iter()).enumerate() {
                assert_json_number_eq(av, ev, &format!("{what}[{i}]"));
            }
        }
        (Value::Object(a), Value::Object(e)) => {
            for (key, ev) in e {
                let av = a.get(key).unwrap_or_else(|| panic!("{what}：缺少键 {key}"));
                assert_json_number_eq(av, ev, &format!("{what}.{key}"));
            }
        }
        _ => assert_eq!(actual, expected, "{what}"),
    }
}

#[test]
fn strength_zero_style_segment_equals_neutral() {
    let library = builtin();
    for preset in &library.presets {
        let ops = expand_preset(preset, 0.0, &Map::new(), false)
            .unwrap_or_else(|e| panic!("预设 {} strength 0 展开失败：{e:?}", preset.id));
        for (expanded, recipe) in ops.iter().zip(preset.style_ops.iter()) {
            let params = expanded.params.as_object().unwrap();
            for (key, neutral_value) in &recipe.neutral {
                assert_json_number_eq(
                    params.get(key).expect("展开参数必须含配方全部键"),
                    neutral_value,
                    &format!(
                        "预设 {} 的 {} 参数 {key} 在 strength=0 时必须恰等于中性值",
                        preset.id, recipe.type_name
                    ),
                );
            }
            for (key, recipe_value) in recipe.params.as_object().unwrap() {
                if !recipe.neutral.contains_key(key) {
                    assert_eq!(
                        params.get(key),
                        Some(recipe_value),
                        "预设 {} 的 {} 固定参数 {key} 不许被 strength 动",
                        preset.id,
                        recipe.type_name
                    );
                }
            }
        }
    }
}

/// **黑白 op 的 strength 插值**（期 4 D2-2）：`amount` 的中性值恒为 0，
#[test]
fn preset_strength_interpolates_bw_amount() {
    let preset: StylePreset = serde_json::from_value(json!({
        "id": "test_bw",
        "name_zh": "测试黑白",
        "name_en": "Test B&W",
        "status": "needs_review",
        "tags": [],
        "suitable": [],
        "caution": [],
        "description": "测试用",
        "notes": "测试用",
        "correction": {"baseline": "full", "ops": []},
        "style_ops": [{
            "kind": "adjustment",
            "type": "black_and_white",
            "params": {"weights": [0.2126, 0.7152, 0.0722], "amount": 0.8},
            "neutral": {}
        }]
    }))
    .expect("测试预设必须能构造");
    let amount_at = |strength: f64| {
        let ops = expand_preset(&preset, strength, &Map::new(), false)
            .unwrap_or_else(|e| panic!("strength {strength} 展开失败：{e:?}"));
        ops[0]
            .params
            .get("amount")
            .and_then(Value::as_f64)
            .expect("展开参数必须含 amount")
    };
    assert!(
        (amount_at(1.0) - 0.8).abs() < 1e-9,
        "strength=1 时 amount 应为著录值 0.8"
    );
    assert!(
        (amount_at(0.5) - 0.4).abs() < 1e-9,
        "strength=0.5 时 amount 应为 0.4"
    );
    assert!(
        (amount_at(0.0) - 0.0).abs() < 1e-9,
        "strength=0 时 amount 应为 0（恒等）"
    );
}

#[test]
fn expand_rejects_bad_strength_and_unknown_knob_with_names() {
    let library = builtin();
    let preset = &library.presets[0];
    let err = expand_preset(preset, 1.5, &Map::new(), true).unwrap_err();
    let detail = err.context.detail.clone().unwrap_or_default();
    assert!(detail.contains("1.5"), "越界报错必须写出收到的值：{detail}");
    let mut knobs = Map::new();
    knobs.insert("no_such_knob".to_owned(), json!(0.5));
    let err = expand_preset(preset, 1.0, &knobs, true).unwrap_err();
    let detail = err.context.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("no_such_knob"),
        "未知旋钮报错必须写出旋钮名：{detail}"
    );
    let known = preset.knobs[0].id.clone();
    let mut knobs = Map::new();
    knobs.insert(known.clone(), json!(7.0));
    let err = expand_preset(preset, 1.0, &knobs, true).unwrap_err();
    let detail = err.context.detail.clone().unwrap_or_default();
    assert!(
        detail.contains(&known) && detail.contains('7'),
        "旋钮越界报错必须写出旋钮名与值：{detail}"
    );
}

#[test]
fn knob_override_changes_only_its_target_param() {
    let library = builtin();
    for preset in &library.presets {
        let knob = &preset.knobs[0];
        let base = expand_preset(preset, 1.0, &Map::new(), true).unwrap();
        let mut knobs = Map::new();
        knobs.insert(knob.id.clone(), json!(knob.max));
        let moved = expand_preset(preset, 1.0, &knobs, true).unwrap();
        assert_eq!(base.len(), moved.len());
        for (b, m) in base.iter().zip(moved.iter()) {
            let is_target = knob
                .targets
                .iter()
                .any(|t| m.segment == "style" && m.index == t.op);
            if !is_target {
                assert_eq!(
                    b.params, m.params,
                    "预设 {} 旋钮 {} 不许动非目标操作 {}",
                    preset.id, knob.id, m.object_id
                );
            } else {
                let target_params: Vec<&str> =
                    knob.targets.iter().map(|t| t.param.as_str()).collect();
                let bo = b.params.as_object().unwrap();
                let mo = m.params.as_object().unwrap();
                for key in bo.keys() {
                    if !target_params.contains(&key.as_str()) {
                        assert_eq!(
                            bo.get(key),
                            mo.get(key),
                            "预设 {} 旋钮 {} 不许动目标操作 {} 的非目标参数 {key}",
                            preset.id,
                            knob.id,
                            m.object_id
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn unknown_preset_error_lists_the_missing_id() {
    let library = builtin();
    let err = find_preset(&library, "no_such_preset").unwrap_err();
    let detail = err.context.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("no_such_preset"),
        "未知预设报错必须写出收到的 id：{detail}"
    );
}

/// 「抬黑点」类旋钮的方向守卫：fade（小清新）与 matte（电影）必须抬
#[test]
fn lift_knobs_raise_curve_first_point_not_levels_black() {
    let library = builtin();
    for (preset_id, knob_id) in [("japanese_airy", "fade"), ("cinema", "matte")] {
        let preset = find_preset(&library, preset_id).unwrap();
        let first_point_y = |knob_value: f64| -> f64 {
            let mut knobs = Map::new();
            knobs.insert(knob_id.to_owned(), json!(knob_value));
            let ops = expand_preset(preset, 1.0, &knobs, false).unwrap();
            let curves = ops
                .iter()
                .find(|op| op.segment == "style" && op.type_name == "curves")
                .unwrap_or_else(|| panic!("预设 {preset_id} 风格段必须有 curves 操作"));
            curves.params["points"][0][1]
                .as_f64()
                .expect("曲线首点 y 必须是数字")
        };
        let (low, high) = (first_point_y(0.0), first_point_y(1.0));
        assert!(
                high > low,
                "预设 {preset_id} 旋钮 {knob_id} 必须越拧黑点抬得越高（首点 y：0 档 {low} → 1 档 {high}）"
            );
    }
}

/// 盒式降采样：长边 ≤ max_edge 时原样（逐字节同一份）；超出时
#[test]
fn box_downsample_identity_and_average() {
    let pixels = vec![
        10u8, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
    ];
    let (out, w, h) = box_downsample(&pixels, 2, 2, 512);
    assert_eq!((w, h), (2, 2));
    assert_eq!(out, pixels, "长边内不降采样，必须逐字节原样");
    let mut big = vec![0u8; 4 * 2 * 4];
    for (index, pixel) in big.chunks_exact_mut(4).enumerate() {
        let x = index % 4;
        pixel[0] = (x * 64) as u8;
        pixel[1] = 0;
        pixel[2] = 0;
        pixel[3] = 255;
    }
    let (out, w, h) = box_downsample(&big, 4, 2, 2);
    assert_eq!((w, h), (2, 1));
    assert_eq!(out[0], 32, "左盒红均值 (0+64+0+64)/4 = 32，得到 {}", out[0]);
    assert_eq!(
        out[4], 160,
        "右盒红均值 (128+192+128+192)/4 = 160，得到 {}",
        out[4]
    );
}

/// render 参数解析：缺省 max_edge 512 / format jpeg；非法值与未知键
#[test]
fn parse_preview_render_defaults_and_rejections() {
    let none = parse_preview_render(&json!({})).unwrap();
    assert!(none.is_none(), "不给 render 必须返回 None（老行为）");
    let render = parse_preview_render(&json!({"render": {}}))
        .unwrap()
        .expect("空 render 对象应取缺省");
    assert_eq!(render.max_edge, 512);
    assert_eq!(render.format, PreviewFormat::Jpeg);
    let render = parse_preview_render(&json!({"render": {"max_edge": 128, "format": "png"}}))
        .unwrap()
        .expect("合法 render 应解析");
    assert_eq!(render.max_edge, 128);
    assert_eq!(render.format, PreviewFormat::Png);
    for bad in [
        json!({"render": {"max_edge": 64}}),
        json!({"render": {"max_edge": 4096}}),
        json!({"render": {"max_edge": 100.5}}),
        json!({"render": {"format": "webp"}}),
        json!({"render": {"quality": 90}}),
        json!({"render": "jpeg"}),
    ] {
        assert!(
            parse_preview_render(&bad).is_err(),
            "非法 render 参数必须拒绝：{bad}"
        );
    }
}

/// 尺度标注：含 clarity ⇒ 非空且点名；全是逐像素操作 ⇒ 空串。
#[test]
fn preview_scale_notes_names_sensitive_ops() {
    let library = builtin();
    let ccd = library
        .presets
        .iter()
        .find(|p| p.id == "ccd")
        .expect("ccd 预设存在");
    let ops = expand_preset(ccd, 1.0, &Map::new(), true).unwrap();
    assert!(
        ops.iter().any(|op| op.type_name == "clarity"),
        "ccd 展开串应含 clarity（前提）"
    );
    let notes = preview_scale_notes(&ops);
    assert!(
        notes.contains("clarity"),
        "含 clarity 时 scale_notes 必须点名：{notes}"
    );
    let clean_ops = [
        ExpandedOp {
            segment: "style".to_owned(),
            index: 0,
            kind: "adjustment".to_owned(),
            type_name: "exposure".to_owned(),
            params: json!({"ev": 0.1}),
            object_id: "synthetic_0".to_owned(),
        },
        ExpandedOp {
            segment: "style".to_owned(),
            index: 1,
            kind: "adjustment".to_owned(),
            type_name: "saturation".to_owned(),
            params: json!({"amount": 1.1}),
            object_id: "synthetic_1".to_owned(),
        },
    ];
    assert_eq!(
        preview_scale_notes(&clean_ops),
        "",
        "不含尺度敏感操作时 scale_notes 必须为空"
    );
}

/// C5-9：错误路径上删除失败的警告必须拼进错误 detail（否则残留
#[test]
fn delete_warnings_are_appended_to_error_detail() {
    let error = preset_err("渲染失败".to_owned());
    let warnings =
        vec!["临时文档 preview_abc 删除失败：文档正在使用中（残留文档需手动删除）".to_owned()];
    let merged = with_delete_warnings(error, &warnings);
    let detail = merged.context.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("渲染失败"),
        "原错误 detail 不得丢失：{detail}"
    );
    assert!(
        detail.contains("preview_abc") && detail.contains("删除失败"),
        "删除失败的临时文档 id 与原因必须进 detail：{detail}"
    );
    assert_eq!(merged.code, ErrorCode::InvalidArgument, "合并不得改错误码");
    let plain = preset_err("渲染失败".to_owned());
    let untouched = with_delete_warnings(plain, &[]);
    assert_eq!(
        untouched.context.detail.as_deref(),
        Some("渲染失败"),
        "无警告时 detail 不得动"
    );
}
