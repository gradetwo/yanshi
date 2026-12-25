#[cfg(test)]
use super::*;
#[test]
fn dtimes_reach_the_engine() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/brushes/");
    let text = std::fs::read_to_string(format!("{root}Clouds.myb"))
        .or_else(|_| std::fs::read_to_string(format!("{root}Blender.myb")))
        .or_else(|_| std::fs::read_to_string(format!("{root}blending.myb")))
        .expect("读不到测试用 .myb");
    let mut brush = hokusai::myb::from_str(&text).expect("解析 .myb 失败");
    brush
        .get_mut(hokusai::BrushSetting::Speed1Slowness)
        .base_value = 1.0;
    brush.get_mut(hokusai::BrushSetting::Speed1Gamma).base_value = 1.0;
    brush
        .get_mut(hokusai::BrushSetting::DabsPerSecond)
        .base_value = 200.0;

    let points: Vec<(f64, f64, f64)> = (0..12)
        .map(|i| (40.0 + i as f64 * 18.0, 60.0 + (i % 3) as f64 * 6.0, 1.0))
        .collect();
    let stamp = |dtimes: &[f64]| {
        let mut state = hokusai::BrushState::default();
        let mut surface = hokusai::tile_mem::MemSurface::new();
        let mut previous = None;
        let steps = super::stamp_stroke_from(
            &brush,
            &mut state,
            &mut surface,
            &points,
            &mut previous,
            dtimes,
            super::tools_brush::BrushSensors::default(),
            false,
        );
        let region = super::PaintRegion::from_bounds((0, 0, 255, 159, 256, 160));
        let (rgba, _) = super::read_surface_region(&surface, region);
        (steps, rgba)
    };
    let fast: Vec<f64> = vec![0.005; points.len()];
    let slow: Vec<f64> = vec![0.5; points.len()];
    let (fast_steps, fast_pixels) = stamp(&fast);
    let (slow_steps, slow_pixels) = stamp(&slow);
    assert_eq!(
        fast_steps, slow_steps,
        "步数不该随 dtimes 变（真正的差别应当在像素上）"
    );
    assert_ne!(
        fast_pixels, slow_pixels,
        "同一串点只改 dtimes（5ms vs 500ms）却产出**完全相同**的像素 \
         => 时间没有真正影响引擎（接线断了，或这套设置不吃时间）"
    );
}

#[test]
fn tremor_is_band_limited_and_off_by_default() {
    let line: Vec<(f64, f64, f64)> = (0..40).map(|i| (i as f64 * 8.0, 100.0, 0.5)).collect();
    assert_eq!(super::apply_tremor(&line, 0.0, 7), line);
    let jittered = super::apply_tremor(&line, 1.0, 7);
    assert_eq!(jittered.len(), line.len());
    let mut max_step: f64 = 0.0;
    for pair in jittered.windows(2) {
        let d = (pair[1].1 - pair[0].1).abs();
        max_step = max_step.max(d);
    }
    assert!(
        max_step < 1.2,
        "带限噪声的相邻位移增量应当很小（白噪声会跳几像素）：最大 {max_step}"
    );
    let moved = jittered
        .iter()
        .zip(line.iter())
        .filter(|(a, b)| (a.1 - b.1).abs() > 0.05)
        .count();
    assert!(moved > 5, "颤动能动起来的点太少：{moved}");
    for point in &jittered {
        assert!((point.1 - 100.0).abs() <= 2.5 + 1e-9, "偏移越界：{point:?}");
    }
    assert_eq!(jittered, super::apply_tremor(&line, 1.0, 7));
    assert_ne!(
        jittered,
        super::apply_tremor(&line, 1.0, 8),
        "换种子应当换波形"
    );
    assert!((jittered[0].1 - 100.0).abs() <= 2.5 + 1e-9);
}

#[test]
fn glaze_passes_are_interleaved_and_off_by_default() {
    let line: Vec<(f64, f64, f64)> = (0..5).map(|i| (i as f64 * 10.0, 50.0, 0.5)).collect();
    assert_eq!(super::apply_glaze_passes(&line, 1, 3.0), line);
    assert_eq!(super::apply_glaze_passes(&line, 3, 0.0), line);
    let glazed = super::apply_glaze_passes(&line, 3, 4.0);
    assert_eq!(glazed.len(), line.len() * 3, "3 遍应当把点数乘 3");
    assert!((glazed[0].0 - glazed[1].0).abs() < 1e-9);
    assert!((glazed[1].0 - glazed[2].0).abs() < 1e-9);
    assert!((glazed[0].1 - glazed[1].1).abs() > 1.0, "三遍必须真的错开");
    assert!((glazed[1].1 - 50.0).abs() < 1e-9, "中间那遍应当在原位");
    for point in &glazed {
        assert!((point.1 - 50.0).abs() <= 4.0 * 2.0 + 1e-9);
    }
    assert_eq!(glazed, super::apply_glaze_passes(&line, 3, 4.0));
}

#[test]
fn curvature_dwell_is_off_by_default_and_denser_at_corners() {
    let straight: Vec<(f64, f64, f64)> = (0..5).map(|i| (i as f64 * 10.0, 0.0, 0.5)).collect();
    assert_eq!(
        super::apply_curvature_dwell(&straight, 0.0).len(),
        straight.len(),
        "dwell=0 时不许改点列"
    );
    assert_eq!(
        super::apply_curvature_dwell(&straight, 1.0).len(),
        straight.len(),
        "直线没有曲率，不该驻留"
    );
    let corner = vec![(0.0, 0.0, 0.5), (10.0, 0.0, 0.5), (10.0, 10.0, 0.5)];
    let dwelled = super::apply_curvature_dwell(&corner, 1.0);
    assert!(
        dwelled.len() > corner.len(),
        "拐角处应当多插点：{} vs {}",
        dwelled.len(),
        corner.len()
    );
    assert_eq!(dwelled.first().copied(), Some(corner[0]));
    assert_eq!(dwelled.last().copied(), Some(corner[2]));
    assert_eq!(dwelled, super::apply_curvature_dwell(&corner, 1.0));
}

#[test]
fn humanize_envelope_is_asymmetric() {
    let mut points: Vec<(f64, f64, f64)> = (0..33).map(|i| (i as f64 * 10.0, 100.0, 1.0)).collect();
    let base = points.clone();
    super::apply_humanize_envelope(&mut points);
    for (i, point) in points.iter().enumerate() {
        let t = i as f64 / 32.0;
        if (0.4..=0.6).contains(&t) {
            assert!(
                (point.2 - 1.0).abs() < 1e-9,
                "中段压力不该被改：t={t} 得到 {}",
                point.2
            );
        }
    }
    assert!(
        points[0].2 < 0.3,
        "起笔第一点压力应明显下降，实测 {}",
        points[0].2
    );
    assert!(
        points[32].2 < 0.3,
        "收笔最后一点压力应明显下降，实测 {}",
        points[32].2
    );
    for (after, before) in points.iter().zip(base.iter()) {
        assert_eq!(after.0, before.0);
        assert_eq!(after.1, before.1);
    }
    let head_low = (0..=16).filter(|i| points[*i].2 < 0.5).count();
    let tail_low = (16..33).filter(|i| points[*i].2 < 0.5).count();
    assert!(
        tail_low > head_low,
        "收笔侧的过渡应比起笔侧长（12% vs 28%）：起笔侧 {head_low} 个低压力点 vs 收笔侧 {tail_low}"
    );
}

use super::ALL_TOOLS;

#[test]
fn brush_preview_surface_covers_the_settings_its_implementation_reads() {
    let spec = ALL_TOOLS
        .iter()
        .find(|tool| tool.name == "brush_preview")
        .expect("笔刷预览这个工具应当在清单里");
    let declared: Vec<&str> = spec.params.iter().map(|parameter| parameter.name).collect();
    for needed in [
        "brush", "size", "color", "points", "color_to", "smooth", "opacity", "hardness",
    ] {
        assert!(
            declared.contains(&needed),
            "brush_preview 的实现会读 {needed}，而参数面里没有 ⇒ 调用方会收到「不接受参数 {needed}」并且无从知道它可以覆盖它；declared = {declared:?}"
        );
    }
}

#[test]
fn every_registered_tool_has_a_documented_example() {
    let missing: Vec<&str> = super::ALL_TOOLS
        .iter()
        .map(|tool| tool.name)
        .filter(|name| {
            !super::TOOL_EXAMPLES
                .iter()
                .any(|(documented, _)| documented == name)
        })
        .collect();
    assert!(
        missing.is_empty(),
        "这些工具没有可照抄的示例 ⇒ 补进 TOOL_EXAMPLES：{missing:?}"
    );
}

#[test]
fn every_documented_example_only_uses_declared_parameters() {
    for (name, example) in super::TOOL_EXAMPLES {
        let spec = super::ALL_TOOLS
            .iter()
            .find(|tool| tool.name == *name)
            .unwrap_or_else(|| panic!("示例引用了不存在的工具：{name}"));
        let declared: Vec<&str> = spec.params.iter().map(|parameter| parameter.name).collect();
        let parsed: serde_json::Value = serde_json::from_str(example)
            .unwrap_or_else(|error| panic!("{name} 的示例不是合法 JSON：{error}"));
        if let Some(steps) = parsed.as_array() {
            let last = steps.last().expect("多步示例不能是空数组");
            assert_eq!(
                last.get("tool").and_then(serde_json::Value::as_str),
                Some(*name),
                "{name} 的多步示例**最后一步必须是它自己**"
            );
            for step in steps {
                let step_tool = step
                    .get("tool")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| panic!("{name} 的多步示例缺少 tool 字段"));
                let step_spec = super::ALL_TOOLS
                    .iter()
                    .find(|tool| tool.name == step_tool)
                    .unwrap_or_else(|| panic!("{name} 的多步示例引用了不存在的工具：{step_tool}"));
                let step_declared: Vec<&str> = step_spec
                    .params
                    .iter()
                    .map(|parameter| parameter.name)
                    .collect();
                let arguments = step
                    .get("arguments")
                    .expect("多步示例的每一步都要有 arguments");
                for key in arguments
                    .as_object()
                    .expect("arguments 应当是 JSON 对象")
                    .keys()
                {
                    assert!(
                        step_declared.contains(&key.as_str()),
                        "{step_tool} 的这一步用了 `{key}`，但它的参数面里没有它 ⇒ 抄走会被拒；declared = {step_declared:?}"
                    );
                }
            }
            continue;
        }
        for key in parsed.as_object().expect("示例应当是一个 JSON 对象").keys() {
            assert!(
                declared.contains(&key.as_str()),
                "{name} 的示例用了 `{key}`，但该工具的参数面里没有它 ⇒ 抄走会被拒；declared = {declared:?}"
            );
        }
    }
}

fn json_shape(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn smart_shape_hole_center_excluded() {
    let v = json_shape(
        r#"{"type":"rect","x":0,"y":0,"w":100,"h":100,
            "holes":[[[40,40],[60,40],[60,60],[40,60]]]}"#,
    );
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(p.contains(10.0, 10.0), "外层点应在内");
    assert!(!p.contains(50.0, 50.0), "孔洞中心必须被排除");
    assert!(!p.contains(200.0, 200.0), "外层外应在外");
}

#[test]
fn smart_shape_hole_object_forms() {
    let v = json_shape(
        r#"{"type":"polygon","points":[[0,0],[100,0],[100,100],[0,100]],
            "holes":[{"type":"ellipse","x":40,"y":40,"w":20,"h":20}]}"#,
    );
    let p = parse_smart_shape(&v, "test").unwrap();
    assert_eq!(p.holes.len(), 1);
    assert!(!p.contains(50.0, 50.0), "椭圆孔心应被排除");
    assert!(p.contains(10.0, 10.0));
}

#[test]
fn smart_shape_ellipse_hole_is_round_not_square() {
    let v = json_shape(
        r#"{"type":"rect","x":0,"y":0,"w":100,"h":100,
            "holes":[{"type":"ellipse","x":40,"y":40,"w":20,"h":20}]}"#,
    );
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(!p.contains(50.0, 50.0), "圆心在孔内");
    assert!(p.contains(41.0, 41.0), "圆角外应在内（若误判为方孔则变红）");
}

#[test]
fn smart_shape_polygon_with_holes_alias() {
    let v = json_shape(
        r#"{"type":"polygon_with_holes","points":[[0,0],[100,0],[100,100],[0,100]],
            "holes":[[[40,40],[60,40],[60,60],[40,60]]]}"#,
    );
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(matches!(p.outer, PrimShape::Polygon { .. }));
    assert!(!p.contains(50.0, 50.0));
}

#[test]
fn smart_shape_area_subtracts_holes() {
    let v = json_shape(
        r#"{"type":"rect","x":0,"y":0,"w":100,"h":100,
            "holes":[[[40,40],[60,40],[60,60],[40,60]]]}"#,
    );
    let p = parse_smart_shape(&v, "test").unwrap();
    let area = p.area();
    assert!(
        (area - 9600.0).abs() < 1.0,
        "面积应为 10000-400=9600，得到 {area}"
    );
}

#[test]
fn smart_shape_path_d_form_is_a_real_path() {
    let v = json_shape(r#"{"type":"path","d":"M20 100 L100 20 L180 100 Z"}"#);
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(matches!(p.outer, PrimShape::Path { .. }));
    assert_eq!(p.outer.kind_str(), "path");
    assert_eq!(p.bbox, (20.0, 20.0, 180.0, 100.0));
    assert!(p.contains(100.0, 73.0), "三角形质心应在内");
    assert!(!p.contains(30.0, 30.0), "左上在三角形外（斜边 x+y=120）");
    let area = p.area();
    assert!(
        (area - 6400.0).abs() < 48.0,
        "三角形面积应为 6400，得到 {area}"
    );
}

#[test]
fn smart_shape_bare_d_without_type_is_path_not_default_rect() {
    let v = json_shape(r#"{"d":"M20 100 L100 20 L180 100 Z"}"#);
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(matches!(p.outer, PrimShape::Path { .. }));
    assert_ne!(p.bbox, (0.0, 0.0, 100.0, 100.0), "bbox 不该是缺省矩形");
    assert!(!p.contains(10.0, 10.0), "缺省矩形内、三角形外 ⇒ 必须在外");
    assert!(p.contains(100.0, 73.0), "三角形质心应在内");
}

#[test]
fn smart_shape_no_type_with_only_rect_keys_stays_rect() {
    let v = json_shape(r#"{"x":5,"y":5,"w":10,"h":10}"#);
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(matches!(p.outer, PrimShape::Rect { .. }));
    assert!(p.contains(10.0, 10.0));
    assert!(!p.contains(50.0, 50.0));
}

#[test]
fn smart_shape_curve_d_area_is_path_area_not_default_rect() {
    let v = json_shape(r#"{"d":"M 150,120 C 200,70 260,170 300,120 Z"}"#);
    let p = parse_smart_shape(&v, "fit_background_field").unwrap();
    let (x0, y0, x1, y1) = p.bbox;
    assert!(
        (x0 - 150.0).abs() < 0.5 && (x1 - 300.0).abs() < 0.5,
        "bbox x 应为 150..300，实测 {p:?}"
    );
    assert!(
        (104.0..=107.0).contains(&y0),
        "bbox y0 应 ≈105.6，实测 {y0}"
    );
    assert!(
        (133.0..=136.0).contains(&y1),
        "bbox y1 应 ≈134.5，实测 {y1}"
    );
    let area = p.area();
    assert!(
        (1250.0..=1600.0).contains(&area),
        "曲线路径面积应 ≈1400（双叶之和，解析积分 ≈1.42e3），实测 {area}（缺省矩形会给 10000）"
    );
}

#[test]
fn smart_shape_path_subpaths_fill_rules() {
    let subs = r#"[
        {"start":[0,0],"closed":true,"segments":[{"op":"L","to":[100,0]},{"op":"L","to":[100,100]},{"op":"L","to":[0,100]}]},
        {"start":[40,40],"closed":true,"segments":[{"op":"L","to":[60,40]},{"op":"L","to":[60,60]},{"op":"L","to":[40,60]}]}
    ]"#;
    let even = json_shape(&format!(
        r#"{{"type":"path","fill_rule":"evenodd","subpaths":{subs}}}"#
    ));
    let p = parse_smart_shape(&even, "test").unwrap();
    assert!(!p.contains(50.0, 50.0), "evenodd：内环中心是孔");
    assert!(p.contains(10.0, 10.0), "evenodd：外环内、内环外应在内");
    let area = p.area();
    assert!(
        (area - 9600.0).abs() < 64.0,
        "evenodd 面积应为 10000-400=9600，得到 {area}"
    );
    let non = json_shape(&format!(
        r#"{{"type":"path","fill_rule":"nonzero","subpaths":{subs}}}"#
    ));
    let p = parse_smart_shape(&non, "test").unwrap();
    assert!(p.contains(50.0, 50.0), "nonzero 同向嵌套：内环中心被填回");
}

#[test]
fn smart_shape_path_errors_point_the_way() {
    let v = json_shape(r#"{"type":"path"}"#);
    let err = parse_smart_shape(&v, "smart_fill").unwrap_err();
    let text = format!("{err:?}");
    assert!(text.contains("必须给"), "实测：{text}");
    assert!(text.contains("subpaths"), "实测：{text}");
    let v = json_shape(
        r#"{"type":"path","d":"M0 0 L1 1 Z","subpaths":[{"start":[0,0],"segments":[{"op":"L","to":[1,1]}]}]}"#,
    );
    let err = parse_smart_shape(&v, "smart_fill").unwrap_err();
    assert!(format!("{err:?}").contains("只能给一个"), "实测：{err:?}");
    let v = json_shape(r#"{"type":"path","d":"M0 0 X9 9"}"#);
    let err = parse_smart_shape(&v, "smart_fill").unwrap_err();
    assert!(format!("{err:?}").contains("d 非法"), "实测：{err:?}");
    let v = json_shape(r#"{"type":"blob","x":0,"y":0}"#);
    let err = parse_smart_shape(&v, "smart_fill").unwrap_err();
    let text = format!("{err:?}");
    assert!(text.contains("不支持的 shape type"), "实测：{text}");
    assert!(text.contains("path"), "支持列表应含 path，实测：{text}");
}

#[test]
fn smart_shape_no_holes_backward_compat() {
    let v = json_shape(r#"{"type":"rect","x":10,"y":20,"w":30,"h":40}"#);
    let p = parse_smart_shape(&v, "test").unwrap();
    assert!(p.holes.is_empty());
    assert_eq!(p.bbox, (10.0, 20.0, 40.0, 60.0));
    assert!(p.contains(25.0, 30.0));
    assert!(!p.contains(0.0, 0.0));
}

fn glaze_e2e(
    doc_id: &str,
    shape: serde_json::Value,
) -> std::result::Result<serde_json::Value, String> {
    let mut workspace =
        Workspace::in_memory(crate::document::DocumentSettings::default()).with_assets_dir(Some(
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
        ));
    workspace
        .create_document(
            crate::document::NewDocument::new(doc_id, 300, 300),
            "test:1",
            "s",
        )
        .map_err(|e| format!("{e:?}"))?;
    let mut ctx = ToolContext::new(&mut workspace, doc_id, "test:1", "s");
    write_create_layer(&mut ctx, &json!({"layer_id": "p", "name": "p"}))
        .map_err(|e| format!("{e:?}"))?;
    write_smart_glaze(
        &mut ctx,
        &json!({
            "layer_id": "p",
            "shape": shape,
            "color": [0.86, 0.24, 0.16, 1.0],
            "layers": 3,
            "size": 15.0,
        }),
    )
    .map_err(|e| format!("{e:?}"))
}

#[test]
fn smart_glaze_true_ellipse_produces_strokes() {
    let r = glaze_e2e(
        "glaze_ellipse_doc",
        json!({"type": "ellipse", "cx": 150.0, "cy": 150.0, "rx": 100.0, "ry": 40.0}),
    )
    .expect("真椭圆 glaze 不应报错");
    let strokes = r["strokes"].as_u64().unwrap_or(0);
    assert!(
        strokes >= 20,
        "真椭圆作用量（成功笔触数）应显著 >0，实测 {strokes}"
    );
    let lines: Vec<u64> = r["layer_lines"]
        .as_array()
        .map(|arr| arr.iter().map(|v| v.as_u64().unwrap_or(0)).collect())
        .unwrap_or_default();
    assert_eq!(lines.len(), 3, "应有 3 层记录，实测 {lines:?}");
    assert!(
        lines.iter().all(|&n| n > 0),
        "每一层都应有排线（基线下全为 0），实测 {lines:?}"
    );
    assert_eq!(r["failed"], json!(0), "不应有失败笔触：{r}");
}

#[test]
fn smart_glaze_circle_unchanged_identity() {
    let circle = glaze_e2e(
        "glaze_circle_doc",
        json!({"type": "circle", "cx": 150.0, "cy": 150.0, "r": 60.0}),
    )
    .expect("圆 glaze 应成功");
    let as_ellipse = glaze_e2e(
        "glaze_circle_as_ellipse_doc",
        json!({"type": "ellipse", "cx": 150.0, "cy": 150.0, "rx": 60.0, "ry": 60.0}),
    )
    .expect("rx==ry 的 ellipse 应与圆一致");
    assert_eq!(circle["layer_lines"], as_ellipse["layer_lines"]);
    assert_eq!(circle["strokes"], as_ellipse["strokes"]);
    assert_eq!(circle["layer_dab_alphas"], as_ellipse["layer_dab_alphas"]);
    assert_eq!(circle["strokes"], json!(37), "圆作用量与基线对照");
    assert_eq!(
        circle["layer_lines"],
        json!([13, 13, 11]),
        "圆逐层排线与基线对照"
    );
}

fn glaze_cover_count(rx: f64, ry: f64, layers: usize, size: f64, px: f64, py: f64) -> usize {
    (0..layers)
        .filter(|&i| {
            let inset_px = i as f64 * size * 0.18;
            match glaze_ellipse_layer_radii(rx, ry, inset_px) {
                Some((lrx, lry)) => glaze_ellipse_contains(0.0, 0.0, lrx, lry, px, py),
                None => false,
            }
        })
        .count()
}

#[test]
fn smart_glaze_ellipse_q_profile() {
    let q_long = glaze_ellipse_q(0.0, 0.0, 100.0, 40.0, 90.0, 0.0);
    let q_short = glaze_ellipse_q(0.0, 0.0, 100.0, 40.0, 0.0, 36.0);
    assert!(
        (q_long - 0.9).abs() < 1e-12,
        "长轴 q 应为 0.9，实测 {q_long}"
    );
    assert!(
        (q_long - q_short).abs() < 1e-12,
        "等 q 点的 q 必须相等：{q_long} vs {q_short}"
    );
    let q_short_far = glaze_ellipse_q(0.0, 0.0, 100.0, 40.0, 0.0, 90.0);
    assert!(
        (q_short_far - 2.25).abs() < 1e-12,
        "短轴 90px 处 q 应为 2.25，实测 {q_short_far}"
    );
}

#[test]
fn smart_glaze_ellipse_layer_radii_rules() {
    assert_eq!(
        glaze_ellipse_layer_radii(60.0, 60.0, 2.7),
        Some((60.0 - 2.7, 60.0 - 2.7)),
        "圆的内缩半轴必须与基线算术逐位一致"
    );
    assert_eq!(
        glaze_ellipse_layer_radii(100.0, 40.0, 0.0),
        Some((100.0, 40.0))
    );
    let (lrx, lry) = glaze_ellipse_layer_radii(100.0, 40.0, 2.7).expect("第 1 层应存在");
    assert!(
        (lrx / lry - 2.5).abs() < 1e-12,
        "内缩后半轴比应保持 2.5，实测 {} / {}",
        lrx,
        lry
    );
    assert!(
        (40.0 - lry - 2.7).abs() < 1e-9,
        "短轴应恰退 2.7px，实测退 {}",
        40.0 - lry
    );
    assert_eq!(glaze_ellipse_layer_radii(100.0, 40.0, 40.0), None);
    assert_eq!(glaze_ellipse_layer_radii(100.0, 40.0, 41.0), None);
}

#[test]
fn smart_glaze_ellipse_cover_count_decays_by_q() {
    let (rx, ry, layers, size) = (100.0, 40.0, 3usize, 15.0f64);
    assert_eq!(glaze_cover_count(rx, ry, layers, size, 0.0, 0.0), 3);
    let c_long = glaze_cover_count(rx, ry, layers, size, 90.0, 0.0);
    let c_short = glaze_cover_count(rx, ry, layers, size, 0.0, 36.0);
    assert_eq!(c_long, 2, "长轴 q=0.9 处应覆盖 2 层，实测 {c_long}");
    assert_eq!(
        c_long, c_short,
        "等 q 点覆盖层数必须相等：长轴 {c_long} vs 短轴 {c_short}"
    );
    assert_eq!(glaze_cover_count(rx, ry, layers, size, 50.0, 0.0), 3);
    assert_eq!(glaze_cover_count(rx, ry, layers, size, 0.0, 20.0), 3);
    let c_short_far = glaze_cover_count(rx, ry, layers, size, 0.0, 90.0);
    assert_eq!(c_short_far, 0, "短轴 90px 处应在椭圆外，实测 {c_short_far}");
    assert!(
        c_long > c_short_far,
        "同欧氏距离下长轴作用量应大于短轴：{c_long} vs {c_short_far}"
    );
    let prof: Vec<usize> = [0.0, 50.0, 90.0, 99.0]
        .iter()
        .map(|&x| glaze_cover_count(rx, ry, layers, size, x, 0.0))
        .collect();
    assert!(
        prof.windows(2).all(|w| w[0] >= w[1]),
        "长轴剖面应单调不增，实测 {prof:?}"
    );
    assert_eq!(prof, vec![3, 3, 2, 1], "长轴剖面数值，实测 {prof:?}");
}

#[test]
fn direction_field_guides_angle_wrap() {
    let v = json_shape(r#"[[0,0,355],[100,0,5]]"#);
    let f = DirectionField::from_guides(&v, (0.0, 0.0, 100.0, 100.0)).unwrap();
    let a = f.angle_at(50.0, 0.0);
    let norm = ((a + 180.0).rem_euclid(360.0)) - 180.0;
    assert!(
        norm.abs() < 10.0,
        "355°/5° 中点应≈0°，得到 {a}（若用角度线性插值会得 180°）"
    );
}

#[test]
fn direction_field_guides_single_point() {
    let v = json_shape(r#"[[30,40,90]]"#);
    let f = DirectionField::from_guides(&v, (0.0, 0.0, 100.0, 100.0)).unwrap();
    let a = f.angle_at(10.0, 10.0);
    assert!((a - 90.0).abs() < 5.0, "单引导点附近应≈90°，得到 {a}");
}

#[test]
fn direction_field_constant() {
    let f = DirectionField::constant(-30.0);
    assert_eq!(f.angle_at(0.0, 0.0), -30.0);
    assert_eq!(f.angle_at(999.0, 999.0), -30.0);
}

#[test]
fn direction_field_from_guides_empty_is_none() {
    let v = json_shape(r#"[]"#);
    assert!(DirectionField::from_guides(&v, (0.0, 0.0, 100.0, 100.0)).is_none());
    let v2 = json_shape(r#"[[0,0]]"#); // 缺角度
    assert!(DirectionField::from_guides(&v2, (0.0, 0.0, 100.0, 100.0)).is_none());
}

#[test]
fn fold_profile_values() {
    let p = get_texture_profile("fold");
    assert!((p.pair_offset_mult - 0.85).abs() < 1e-9);
    assert!((p.dark_l_shift - (-0.16)).abs() < 1e-9);
    assert!((p.light_l_shift - 0.13).abs() < 1e-9);
    assert!((p.len_mult - 7.5).abs() < 1e-9);
    assert!((p.scatter - 0.22).abs() < 1e-9);
    for t in ["canvas", "fabric", "skin", "stone", "wood"] {
        let q = get_texture_profile(t);
        assert_eq!(q.pair_offset_mult, 0.0, "{t} 不应有偶极子");
    }
}

#[test]
fn fold_dipole_colors_light_above_dark() {
    let p = get_texture_profile("fold");
    let base = [0.5, 0.4, 0.3];
    let (_, _, base_l) = rgb_to_hsl(base[0], base[1], base[2]);
    let (dark, light) = fold_dipole_colors(base, p, false);
    let (_, _, ld) = rgb_to_hsl(dark[0], dark[1], dark[2]);
    let (_, _, ll) = rgb_to_hsl(light[0], light[1], light[2]);
    assert!(
        (ld - (base_l - 0.16)).abs() < 0.02,
        "暗笔 L 应为底色-0.16，底色 L={base_l:.2}，得到 {ld:.2}"
    );
    assert!(
        (ll - (base_l + 0.13)).abs() < 0.02,
        "亮笔 L 应为底色+0.13，底色 L={base_l:.2}，得到 {ll:.2}"
    );
    assert!(
        (light[3] - p.base_alpha * 0.85).abs() < 1e-9,
        "亮笔 Alpha 应为 base_alpha×0.85"
    );
}

#[test]
fn fold_emits_paired_strokes() {
    let p = get_texture_profile("fold");
    let mut rng = TextureXorShift(12345);
    let inside = |_x: f64, _y: f64| true;
    let eroded = |_x: f64, _y: f64, _e: f64| true;
    let strokes = plan_texture_strokes(
        &mut rng,
        "fold",
        p,
        0.0,
        0.0,
        400.0,
        400.0,
        160000.0,
        8.0,
        20,
        [0.5, 0.4, 0.3],
        &inside,
        &eroded,
        None,
    );
    assert!(!strokes.is_empty(), "fold 应产出笔触");
    assert_eq!(
        strokes.len() % 2,
        0,
        "fold 应成对发射，得到 {} 笔",
        strokes.len()
    );
    let ratio = strokes[1].size / strokes[0].size;
    assert!(
        (ratio - 1.35).abs() < 1e-9,
        "亮笔应为暗笔 1.35× 宽，得到 {ratio}"
    );
}

#[test]
fn bilinear_field_samples_center_correctly() {
    let px: Vec<u8> = vec![
        0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255,
        255, // y=0: 黑 白 黑 白
        255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0,
        255, // y=1: 白 黑 白 黑
        0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, // y=2
        255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, // y=3
    ];
    let f = BilinearOklabField::build(&px, 4, 4, 4, (0.0, 0.0, 4.0, 4.0));
    let (rgb, _, _) = f.sample_at(2.0, 2.0); // 区域是 0..4 ⇒ 中心是 (2,2) ✓
    let mx = rgb.iter().cloned().fold(0f32, f32::max);
    let mn = rgb.iter().cloned().fold(1f32, f32::min);
    let spread = mx - mn;
    assert!(spread < 0.05, "中心应为灰色（r≈g≈b），得到 {rgb:?}");
    assert!(
        rgb[0] > 0.2 && rgb[0] < 0.9,
        "中心明度应在黑白之间，得到 {rgb:?}（双线性插值错则变红）"
    );
    let (corner, _, _) = f.sample_at(0.2, 0.2);
    assert!(corner[0] < 0.2, "左上角应接近黑，得到 {corner:?}");
}

#[test]
fn field_has_no_crease_at_cell_boundary() {
    let (w, h, s) = (24usize, 4usize, 4usize);
    let mut px: Vec<u8> = Vec::with_capacity(w * h * 4);
    for _y in 0..h {
        for x in 0..w {
            let t = x as f32 / (w - 1) as f32;
            let v = (t * t * 255.0).round().clamp(0.0, 255.0) as u8;
            px.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let f = BilinearOklabField::build(&px, w, h, s, (0.0, 0.0, w as f64, h as f64));
    let lum = |x: f64| {
        let (rgb, _, _) = f.sample_at(x, h as f64 / 2.0);
        0.2126 * f64::from(rgb[0]) + 0.7152 * f64::from(rgb[1]) + 0.0722 * f64::from(rgb[2])
    };
    let d2 = |x: f64, d: f64| (lum(x + d) - 2.0 * lum(x) + lum(x - d)).abs() / (d * d);
    let d = 0.25;
    let knot = (w as f64) / 3.0;
    let mid = (w as f64) / 3.0 + (w as f64) / 6.0;
    let at_knot = d2(knot, d);
    let away = d2(mid, d);
    let ratio = at_knot / away.max(1e-6);
    assert!(
        ratio < 4.0,
        "结点处的二阶差分不应远大于格内（折痕判据）：结点 {at_knot:.4}、格内 {away:.4}、\
         比值 {ratio:.2}（bilinear 会让这个比值到几十 ⇒ 红 ✓）"
    );
}

#[test]
fn oklab_roundtrip_approx() {
    for (r, g, b) in [(255, 0, 0), (0, 255, 0), (0, 0, 255), (128, 128, 128)] {
        let lab = srgb_u8_to_oklab(r, g, b);
        let rgb = oklab_to_srgb_f32(lab[0], lab[1], lab[2]);
        let back = [
            (rgb[0] * 255.0).round() as i32,
            (rgb[1] * 255.0).round() as i32,
            (rgb[2] * 255.0).round() as i32,
        ];
        let orig = [r as i32, g as i32, b as i32];
        for k in 0..3 {
            assert!(
                (back[k] - orig[k]).abs() <= 3,
                "OKLab 往返误差应 ≤3，{orig:?} → {back:?}"
            );
        }
    }
}

#[test]
fn bilinear_field_transparent_pixels_skipped() {
    let mut px = vec![0u8; 2 * 2 * 4];
    px[4] = 255;
    px[5] = 255;
    px[6] = 255;
    px[7] = 255; // (1,0) 白不透明
    px[12] = 255;
    px[13] = 255;
    px[14] = 255;
    px[15] = 255; // (1,1) 白不透明
    let f = BilinearOklabField::build(&px, 2, 2, 4, (0.0, 0.0, 2.0, 2.0));
    let (rgb, _, _) = f.sample_at(1.5, 0.5);
    assert!(
        rgb[0] > 0.9 && rgb[1] > 0.9 && rgb[2] > 0.9,
        "透明像素不应拉低平均，得到 {rgb:?}"
    );
}

#[test]
fn erase_runs_skip_hole() {
    let v = json_shape(
        r#"{"type":"rect","x":0,"y":0,"w":100,"h":100,
            "holes":[[[40,40],[60,40],[60,60],[40,60]]]}"#,
    );
    let p = parse_smart_shape(&v, "test").unwrap();
    let rows = erase_shape_runs(&p, false, 0.0, 0.0, 100.0, 100.0, 10.0, 2.0);
    let mid = &rows[5];
    assert_eq!(mid.len(), 2, "孔洞行应断成两段，得到 {mid:?}");
    assert!(mid[0].1 < 40.0, "左段应在孔左，得到 {mid:?}");
    assert!(mid[1].0 >= 60.0, "右段应在孔右，得到 {mid:?}");
    assert_eq!(rows[1].len(), 1);
}

#[test]
fn erase_runs_invert_covers_outside() {
    let v = json_shape(r#"{"type":"rect","x":40,"y":40,"w":20,"h":20}"#);
    let p = parse_smart_shape(&v, "test").unwrap();
    let rows = erase_shape_runs(&p, true, 0.0, 0.0, 100.0, 100.0, 10.0, 2.0);
    let mid = &rows[5];
    assert_eq!(mid.len(), 2, "反相应擦形状两侧，得到 {mid:?}");
    assert!(mid[0].1 < 40.0);
    assert!(mid[1].0 > 60.0);
}

#[test]
fn shape_from_the_other_vocabulary_is_rejected_not_defaulted() {
    for bad in [
        r#"{"kind":"rect","bbox":{"x":0,"y":1488,"w":3840,"h":1488}}"#,
        r#"{"type":"rect","bbox":{"x":0,"y":0,"w":10,"h":10}}"#,
        r#"{"kind":"circle","bbox":{"x":10,"y":10,"w":10,"h":10}}"#,
    ] {
        let v = json_shape(bad);
        let err = parse_smart_shape(&v, "smart_erase_shape").unwrap_err();
        assert!(
            format!("{err:?}").contains("平铺"),
            "错误信息要写出可用形式，实测：{err:?}"
        );
    }
    let alias = json_shape(r#"{"kind":"rect","x":0,"y":1488,"w":3840,"h":1488}"#);
    assert_eq!(
        parse_smart_shape(&alias, "smart_erase_shape").unwrap().bbox,
        (0.0, 1488.0, 3840.0, 2976.0),
        "`kind` 与 `type` 互为别名 ⇒ 平铺 + kind 必须照旧通过"
    );
    let ok = json_shape(r#"{"type":"rect","x":0,"y":1488,"w":3840,"h":1488}"#);
    assert_eq!(
        parse_smart_shape(&ok, "smart_erase_shape").unwrap().bbox,
        (0.0, 1488.0, 3840.0, 2976.0)
    );
}

#[test]
fn guide_table_straight_line_tangent_zero() {
    let t = GuideTable::build(&[(0.0, 0.0), (100.0, 0.0)]).unwrap();
    let (_, _, tan, kap) = t.at(50.0);
    assert!(tan.abs() < 0.05, "直线切向应≈0，得到 {tan}");
    assert!(kap.abs() < 1e-6, "直线曲率应≈0，得到 {kap}");
    assert!(t.total > 99.0 && t.total < 101.0);
}

#[test]
fn guide_table_arc_length_monotonic() {
    let t = GuideTable::build(&[(0.0, 0.0), (50.0, 30.0), (100.0, 0.0)]).unwrap();
    let mut prev = -1.0;
    for r in &t.rows {
        assert!(r.0 >= prev, "弧长表必须单调递增");
        prev = r.0;
    }
    assert!((t.total - prev).abs() < 1.0, "total 应等于末行 s");
}

#[test]
fn guide_table_curved_has_curvature() {
    let t = GuideTable::build(&[(0.0, 0.0), (50.0, 0.0), (50.0, 50.0)]).unwrap();
    let max_k = t.rows.iter().map(|r| r.4).fold(0f64, f64::max);
    assert!(max_k > 0.01, "转弯处曲率应显著，得到 {max_k}");
}

#[test]
fn guide_table_needs_two_points() {
    assert!(GuideTable::build(&[]).is_none());
    assert!(GuideTable::build(&[(1.0, 1.0)]).is_none());
}

#[test]
fn stroke_path_plan_line_spacing_and_count() {
    let sub = yanshi_render::path::Subpath {
        start: (0.0, 0.0),
        segments: vec![yanshi_render::path::PathSeg::Line { to: (300.0, 0.0) }],
        closed: false,
    };
    let plan = plan_stroke_path(
        &[sub],
        20.0,
        StrokePressureProfile::Constant,
        1.0,
        0.25,
        0.5,
    );
    assert_eq!(plan.skipped_subpaths, 0);
    assert_eq!(plan.strokes.len(), 1);
    let pts = &plan.strokes[0];
    assert_eq!(pts.len(), 76, "点数应为 76，实测 {}", pts.len());
    for pair in pts.windows(2) {
        let d = (pair[1][0] - pair[0][0]).abs();
        assert!(
            (4.0 * 0.99..=4.0 * 1.01).contains(&d),
            "采样间距 {d} 超出 Δs ±1%"
        );
        assert_eq!(pair[0][1], 0.0);
    }
    assert!((plan.length_total - 300.0).abs() < 1e-9);
}

#[test]
fn stroke_path_plan_profiles_and_time() {
    let sub = yanshi_render::path::Subpath {
        start: (0.0, 0.0),
        segments: vec![yanshi_render::path::PathSeg::Line { to: (300.0, 0.0) }],
        closed: false,
    };
    let plan = plan_stroke_path(
        std::slice::from_ref(&sub),
        20.0,
        StrokePressureProfile::Simulate,
        0.8,
        0.25,
        0.5,
    );
    let pts = &plan.strokes[0];
    assert_eq!(pts.first().unwrap()[2], 0.0, "simulate 首点压感应为 0");
    assert_eq!(pts.last().unwrap()[2], 0.0, "simulate 尾点压感应为 0");
    let mid = pts[pts.len() / 2];
    assert!(
        (mid[2] - 0.8).abs() < 1e-6,
        "simulate 中段应满压 0.8，实测 {}",
        mid[2]
    );
    for pair in pts.windows(2) {
        assert!(pair[1][3] > pair[0][3], "time_ms 必须严格单调递增");
    }
    assert_eq!(pts.last().unwrap()[3], 600.0, "末点 time = round(300/0.5)");
    let plan = plan_stroke_path(
        &[sub],
        20.0,
        StrokePressureProfile::Constant,
        0.8,
        0.25,
        0.5,
    );
    assert!(plan.strokes[0].iter().all(|p| (p[2] - 0.8).abs() < 1e-12));
}

#[test]
fn stroke_path_plan_skips_zero_length_and_counts_closed_loop() {
    let zero = yanshi_render::path::Subpath {
        start: (5.0, 5.0),
        segments: vec![yanshi_render::path::PathSeg::Line { to: (5.0, 5.0) }],
        closed: false,
    };
    let line = yanshi_render::path::Subpath {
        start: (0.0, 0.0),
        segments: vec![yanshi_render::path::PathSeg::Line { to: (30.0, 0.0) }],
        closed: false,
    };
    let plan = plan_stroke_path(
        &[zero, line],
        10.0,
        StrokePressureProfile::Constant,
        1.0,
        0.25,
        0.5,
    );
    assert_eq!(plan.skipped_subpaths, 1, "零长子路径应跳过并计数");
    assert_eq!(plan.strokes.len(), 1);
    let closed = yanshi_render::path::Subpath {
        start: (0.0, 0.0),
        segments: vec![
            yanshi_render::path::PathSeg::Line { to: (30.0, 0.0) },
            yanshi_render::path::PathSeg::Line { to: (30.0, 40.0) },
        ],
        closed: true,
    };
    let plan = plan_stroke_path(
        &[closed],
        10.0,
        StrokePressureProfile::Constant,
        1.0,
        0.25,
        0.5,
    );
    assert!(
        (plan.length_total - 120.0).abs() < 1e-9,
        "闭合回环总长应为 120，实测 {}",
        plan.length_total
    );
    let last = plan.strokes[0].last().unwrap();
    assert_eq!((last[0], last[1]), (0.0, 0.0));
}

#[test]
fn color_lut_path_must_stay_inside_the_workspace_root() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("yanshi_lut_root_{pid}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let cube = "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";

    let inside = root.join("good.cube");
    std::fs::write(&inside, cube).unwrap();
    let mut params = serde_json::Map::new();
    params.insert(
        "path".to_owned(),
        Value::String(inside.display().to_string()),
    );
    resolve_lut_path("color_lut", &mut params, Some(root.as_path())).unwrap();
    assert_eq!(
        params.get("size"),
        Some(&json!(2)),
        "root 内的合法 LUT 应当照常导入"
    );

    let outside = std::env::temp_dir().join(format!("yanshi_lut_outside_{pid}.cube"));
    std::fs::write(&outside, cube).unwrap();
    let mut params = serde_json::Map::new();
    params.insert(
        "path".to_owned(),
        Value::String(outside.display().to_string()),
    );
    let err = resolve_lut_path("color_lut", &mut params, Some(root.as_path()))
        .expect_err("root 之外的 path 必须被拒");
    assert!(
        format!("{err}").contains("工作区根目录"),
        "要像 put_blob 一样说清沙箱理由：{err}"
    );

    let mut params = serde_json::Map::new();
    params.insert(
        "path".to_owned(),
        Value::String(format!("file://{}", inside.display())),
    );
    let err = resolve_lut_path("color_lut", &mut params, Some(root.as_path()))
        .expect_err("file:// 必须被拒");
    assert!(
        format!("{err}").contains("scheme"),
        "要指名 scheme 问题：{err}"
    );

    std::fs::remove_dir_all(&root).ok();
    std::fs::remove_file(&outside).ok();
}

#[test]
fn dry_brush_small_width_gets_absolute_pixel_floor() {
    let small = merge_intent_brush_params(&json!({ "dry_brush": 0.35, "size": 3.0 }))
        .unwrap()
        .expect("dry_brush 应产出映射");
    assert!(
        (small["offset_by_random"].as_f64().unwrap() - 1.5 / 1.5).abs() < 1e-9,
        "size 3 时 offset 应被下限抬到 1.5/1.5，实测 {}",
        small["offset_by_random"]
    );
    assert!(
        (small["radius_by_random"].as_f64().unwrap() - 1.0 / 1.5).abs() < 1e-9,
        "size 3 时 radius 抖动应被下限抬到 1.0/1.5，实测 {}",
        small["radius_by_random"]
    );
    let large = merge_intent_brush_params(&json!({ "dry_brush": 0.35, "size": 30.0 }))
        .unwrap()
        .expect("dry_brush 应产出映射");
    assert!(
        (large["offset_by_random"].as_f64().unwrap() - 0.1575).abs() < 1e-9,
        "size 30 时 offset 应保持原值 0.1575，实测 {}",
        large["offset_by_random"]
    );
    assert!(
        (large["radius_by_random"].as_f64().unwrap() - 0.1925).abs() < 1e-9,
        "size 30 时 radius 抖动应保持原值 0.1925，实测 {}",
        large["radius_by_random"]
    );
    let def = merge_intent_brush_params(&json!({ "dry_brush": 0.35 }))
        .unwrap()
        .expect("dry_brush 应产出映射");
    assert!(
        (def["offset_by_random"].as_f64().unwrap() - 0.1575).abs() < 1e-9,
        "缺省 size 时 offset 应保持原值 0.1575，实测 {}",
        def["offset_by_random"]
    );
    assert!(
        merge_intent_brush_params(&json!({ "dry_brush": 0.0, "size": 3.0 }))
            .unwrap()
            .is_none(),
        "dry_brush=0 时不应产出任何映射"
    );
}

#[test]
fn edge_intent_rejects_unknown_values_with_allowed_list() {
    assert!(merge_intent_brush_params(&json!({ "edge": "hard" })).is_ok());
    let soft = merge_intent_brush_params(&json!({ "edge": "soft" }))
        .unwrap()
        .expect("soft 应产出 hardness");
    assert_eq!(soft["hardness"], json!(0.48), "{soft}");
    let lost = merge_intent_brush_params(&json!({ "edge": "lost" }))
        .unwrap()
        .expect("lost 应产出 hardness");
    assert_eq!(lost["hardness"], json!(0.1), "{lost}");

    let err = format!(
        "{}",
        merge_intent_brush_params(&json!({ "edge": "fuzzy" })).unwrap_err()
    );
    assert!(err.contains("fuzzy"), "要点名坏值：{err}");
    for allowed in ["hard", "soft", "lost"] {
        assert!(err.contains(allowed), "要列出可用值 {allowed}：{err}");
    }

    let err = format!(
        "{}",
        merge_intent_brush_params(&json!({ "edge": 1 })).unwrap_err()
    );
    assert!(err.contains("必须是字符串"), "要说明类型要求：{err}");
}

#[test]
fn inflight_tools_refuse_cross_document_targets_for_non_owner_tokens() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    for id in ["doc_a", "doc_b"] {
        workspace
            .create_document(crate::document::NewDocument::new(id, 32, 32), "test:1", "s")
            .unwrap_or_else(|error| panic!("建不出 {id}：{error:?}"));
    }
    let mut ctx = ToolContext::new(&mut workspace, "doc_a", "test:1", "s");
    ctx.role = crate::token::Role::Editor;
    let err = read_get_inflight(&mut ctx, &json!({"doc_id": "*"}))
        .expect_err("editor 令牌不许枚举全部文档的在飞操作");
    let text = format!("{err}");
    assert!(text.contains("owner"), "错误要给出办法：{text}");
    assert!(text.contains("doc_a"), "错误要点名已授权文档：{text}");
    assert!(text.contains('*'), "错误要点名被请求的目标：{text}");
    assert!(
        read_get_inflight(&mut ctx, &json!({"doc_id": "doc_b"})).is_err(),
        "枚举别人的文档同样不许"
    );
    let err = write_cancel_operation(&mut ctx, &json!({"doc_id": "doc_b"}))
        .expect_err("editor 不许打断其他文档的操作");
    assert!(
        format!("{err}").contains("doc_b"),
        "错误要点名被请求文档：{err}"
    );
    assert!(read_get_inflight(&mut ctx, &json!({"doc_id": "doc_a"})).is_ok());
    assert!(read_get_inflight(&mut ctx, &json!({})).is_ok());
    assert!(write_cancel_operation(&mut ctx, &json!({"doc_id": "doc_a"})).is_ok());
    ctx.role = crate::token::Role::Owner;
    assert!(read_get_inflight(&mut ctx, &json!({"doc_id": "*"})).is_ok());
    assert!(write_cancel_operation(&mut ctx, &json!({"doc_id": "doc_b"})).is_ok());
}

#[test]
fn ensure_object_slot_distinguishes_three_states() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_slot", 32, 32),
            "test:1",
            "s",
        )
        .unwrap();
    let mut ctx = ToolContext::new(&mut workspace, "doc_slot", "test:1", "s");
    write_create_layer(&mut ctx, &json!({"layer_id": "L"})).unwrap();
    assert_eq!(
        ensure_object_slot(&mut ctx, "obj_x").unwrap(),
        ObjectSlot::Absent,
        "从未存在的 id 必须是 Absent"
    );
    write_add_effect(
        &mut ctx,
        &json!({
            "layer_id": "L",
            "adjustment_type": "exposure",
            "object_id": "obj_x",
            "params": {"ev": 0.5}
        }),
        EffectKind::Adjustment,
    )
    .unwrap();
    assert_eq!(
        ensure_object_slot(&mut ctx, "obj_x").unwrap(),
        ObjectSlot::Alive,
        "建出后必须是 Alive"
    );
    write_tombstone(&mut ctx, &json!({"object_id": "obj_x"}), "object_id").unwrap();
    assert_eq!(
        ensure_object_slot(&mut ctx, "obj_x").unwrap(),
        ObjectSlot::Tombstoned,
        "删除后对象表留墓碑条目，必须是 Tombstoned（不是 Absent）"
    );
}

#[test]
fn allowlist_empty_intersection_panics_naming_parties() {
    let requested: std::collections::BTreeSet<Profile> =
        [Profile::Photo, Profile::Svg].into_iter().collect();
    let allowlist: std::collections::BTreeSet<&'static str> =
        ["definitely_not_a_tool"].into_iter().collect();
    let tools = ToolRegistry::full().tools().to_vec();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_allowlist(tools, &allowlist, &requested)
    }));
    let payload = result.expect_err("求交为空必须 panic，不许静默返回空注册表");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default();
    assert!(
        message.contains("求交为空"),
        "panic 须点明求交为空：{message}"
    );
    assert!(
        message.contains("photo"),
        "panic 须点名请求方 photo：{message}"
    );
    assert!(message.contains("svg"), "panic 须点名请求方 svg：{message}");
}

#[test]
fn whitelist_trigger_only_for_explicit_subsets() {
    let as_set = |ps: &[Profile]| {
        ps.iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert!(
        whitelist_for(&as_set(&Profile::ALL)).is_none(),
        "ALL 不得收窄"
    );
    assert!(
        whitelist_for(&as_set(&Profile::IMPLEMENTED)).is_none(),
        "IMPLEMENTED（--profile all 的展开）不得收窄"
    );
    assert!(
        whitelist_for(&as_set(&Profile::DEFAULT)).is_none(),
        "DEFAULT 缺省常用集不得收窄（Photo 在此只贡献成员资格）"
    );
    assert!(
        whitelist_for(&as_set(&[Profile::Core, Profile::Collab])).is_none(),
        "不含 Photo/Svg 的请求不收窄"
    );
    let photo_list = whitelist_for(&as_set(&[Profile::Photo])).expect("[Photo] 必须收窄");
    assert_eq!(photo_list.len(), PHOTO_TOOLS.len());
    let union_list =
        whitelist_for(&as_set(&[Profile::Photo, Profile::Svg])).expect("[Photo, Svg] 必须收窄");
    assert!(union_list.len() > photo_list.len());
}

#[test]
fn landed_reason_four_arms() {
    assert_eq!(
        landed_reason(0, 5, 10),
        ("clipped_empty", false),
        "clipped 为 0 ⇒ 裁空，与足迹／delta 无关"
    );
    assert_eq!(
        landed_reason(10, 0, 10),
        ("zero_ink", false),
        "落了面积但足迹为 0 ⇒ 零墨"
    );
    assert_eq!(
        landed_reason(10, 5, 0),
        ("invisible_on_background", false),
        "落了墨但 delta 为 0 ⇒ 白上画白"
    );
    assert_eq!(
        landed_reason(10, 5, 10),
        ("painted", true),
        "三者皆非零 ⇒ 落上了"
    );
}

#[test]
fn landed_reason_precedence_and_boundaries() {
    assert_eq!(
        landed_reason(0, 0, 0),
        ("clipped_empty", false),
        "三者全零 ⇒ 裁空先赢"
    );
    assert_eq!(
        landed_reason(5, 0, 0),
        ("zero_ink", false),
        "足迹与 delta 同零 ⇒ 零墨先于白上画白"
    );
    assert_eq!(landed_reason(1, 1, 1), ("painted", true), "1/1/1 ⇒ 落上了");
    for (clipped, footprint, delta) in [
        (0, 0, 0),
        (0, 1, 1),
        (1, 0, 0),
        (1, 1, 0),
        (1, 1, 1),
        (u64::MAX, u64::MAX, u64::MAX),
    ] {
        let (reason, landed) = landed_reason(clipped, footprint, delta);
        assert_eq!(
            landed,
            reason == "painted",
            "landed 须与 reason 一致：({clipped}, {footprint}, {delta}) ⇒ {reason}/{landed}"
        );
    }
}

#[test]
fn color_space_of_three_arms() {
    assert_eq!(
        color_space_of(&json!([0.2, 0.4, 0.9, 1.0])),
        "linear",
        "浮点数组 ⇒ linear（alpha 恰为 1.0 也不 reroute，与 parse_spec_color 同口径）"
    );
    assert_eq!(
        color_space_of(&json!([115, 97, 77])),
        "srgb_bytes",
        "字节数组 ⇒ srgb_bytes（任一分量 > 1 即字节分支）"
    );
    assert_eq!(
        color_space_of(&json!([200, 200, 200, 1])),
        "srgb_bytes",
        "混合域 [200,200,200,1] ⇒ srgb_bytes（RGB 是字节域，alpha 的 1.0 不改分支）"
    );
    assert_eq!(
        color_space_of(&json!({"r": 115, "g": 97, "b": 77})),
        "srgb_bytes",
        "字节对象式 ⇒ srgb_bytes（任一分量 > 1）"
    );
    assert_eq!(
        color_space_of(&json!({"r": 0.2, "g": 0.4, "b": 0.9})),
        "linear",
        "浮点对象式 ⇒ linear（与 parse_spec_color 对象分支的域切换同口径，不能恒报字节）"
    );
    assert_eq!(color_space_of(&json!("#73391F")), "hex", "hex 字符串 ⇒ hex");
}

#[test]
fn applied_echo_values_echoes_given_values_not_defaults() {
    let applied = applied_echo_values(
        false,
        2000,
        false,
        true,
        "doc-x",
        Some(&json!([0.2, 0.4, 0.9, 1.0])),
        None,
    );
    assert_eq!(
        applied.get("wait_for_render").and_then(Value::as_bool),
        Some(false),
        "wait_for_render:false 必须原样回显，不能恒写缺省 true"
    );
    assert_eq!(
        applied.get("wait_budget_ms").and_then(Value::as_u64),
        Some(2000),
        "wait_budget_ms 必须回显传入的 2000，不能恒写缺省 500"
    );
    assert_eq!(
        applied.get("preview").and_then(Value::as_bool),
        Some(false),
        "preview:false 必须原样回显"
    );
    assert_eq!(
        applied.get("silent").and_then(Value::as_bool),
        Some(true),
        "silent:true 必须原样回显"
    );
    assert_eq!(
        applied.get("doc_id").and_then(Value::as_str),
        Some("doc-x"),
        "doc_id 必须原样回显"
    );
    assert_eq!(
        applied.get("color_space").and_then(Value::as_str),
        Some("linear"),
        "浮点数组 ⇒ color_space linear"
    );
}

#[test]
fn applied_echo_values_omits_color_space_without_color() {
    let applied = applied_echo_values(true, 500, true, false, "doc-x", None, None);
    assert!(
        applied.get("color_space").is_none(),
        "没给 color ⇒ applied 里不该出现 color_space（实测 {:?}）",
        applied.get("color_space")
    );
    assert_eq!(
        applied.get("wait_for_render").and_then(Value::as_bool),
        Some(true),
        "缺省值仍要回显：wait_for_render true"
    );
    assert_eq!(
        applied.get("wait_budget_ms").and_then(Value::as_u64),
        Some(500),
        "缺省值仍要回显：wait_budget_ms 500"
    );
}

#[test]
fn parse_color_space_arg_accepts_only_srgb_and_linear() {
    use yanshi_render::color::ColorSpace;
    assert_eq!(
        parse_color_space_arg(&json!({})).unwrap(),
        None,
        "不传 ⇒ None（缺省量级切换）"
    );
    assert_eq!(
        parse_color_space_arg(&json!({"color_space": null})).unwrap(),
        None,
        "null ⇒ None"
    );
    assert_eq!(
        parse_color_space_arg(&json!({"color_space": "srgb"})).unwrap(),
        Some(ColorSpace::Srgb),
        "srgb ⇒ Srgb"
    );
    assert_eq!(
        parse_color_space_arg(&json!({"color_space": "linear"})).unwrap(),
        Some(ColorSpace::Linear),
        "linear ⇒ Linear"
    );
    let err = parse_color_space_arg(&json!({"color_space": "lab"})).unwrap_err();
    let text = format!("{err:?}");
    assert!(text.contains("srgb"), "非法值报错必须列出 srgb：{text}");
    assert!(text.contains("linear"), "非法值报错必须列出 linear：{text}");
    assert!(
        parse_color_space_arg(&json!({"color_space": 3})).is_err(),
        "非字符串也必须拒绝"
    );
    assert_eq!(
        color_space_from_value(Some(&json!("srgb"))).unwrap(),
        Some(ColorSpace::Srgb),
        "source 里的 \"srgb\" 读回 Srgb"
    );
    assert_eq!(
        color_space_from_value(None).unwrap(),
        None,
        "source 里没记 ⇒ None（老笔触）"
    );
    assert_eq!(
        color_space_from_value(Some(&json!(null))).unwrap(),
        None,
        "source 里记 null ⇒ None"
    );
}

#[test]
fn mixed_color_space_warning_only_for_explicit_linear_gradient_mix() {
    use yanshi_render::color::ColorSpace;
    let linear = Some(ColorSpace::Linear);
    let srgb = Some(ColorSpace::Srgb);
    let note = mixed_color_space_warning(
        Some(&json!([0.47, 0.353, 0.235])),
        Some(&json!({"r": 120, "g": 90, "b": 60})),
        linear,
    )
    .expect("显式 linear＋数组／对象式两端必须报 warning");
    assert!(
        note.contains("混写") && note.contains("linear"),
        "文案必须同时说明混写与显式 linear：{note}"
    );
    assert!(
        note.contains("同一写法"),
        "文案必须给出统一写法的出路：{note}"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!({"r": 120, "g": 90, "b": 60})),
            Some(&json!([0.47, 0.353, 0.235])),
            linear,
        )
        .is_some(),
        "反向（对象式起点＋数组末端）同样是混写，也应报"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!([0.47, 0.353, 0.235])),
            Some(&json!("#785A3C")),
            linear,
        )
        .is_some(),
        "数组端＋hex 端同样是混写，也应报"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!([120, 90, 60])),
            Some(&json!([0.5, 0.2, 0.2])),
            None,
        )
        .is_none(),
        "不传空间时本判据不报（P4 的地盘，合入后不重复）"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!([0.47, 0.353, 0.235])),
            Some(&json!({"r": 120, "g": 90, "b": 60})),
            srgb,
        )
        .is_none(),
        "显式 srgb 下数组也被解释为 sRGB 字节，不应触发"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!([0.47, 0.353, 0.235])),
            Some(&json!([0.5, 0.2, 0.2])),
            linear,
        )
        .is_none(),
        "数组＋数组同为线性，不应触发"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!({"r": 120, "g": 90, "b": 60})),
            Some(&json!("#785A3C")),
            linear,
        )
        .is_none(),
        "对象式＋hex 同为 sRGB 字节族（回显词不同而已），不应触发"
    );
    assert!(
        mixed_color_space_warning(Some(&json!({"r": 120, "g": 90, "b": 60})), None, linear)
            .is_none(),
        "单色对象式＋显式 linear 不属本项（回执 applied 已照实报 srgb_bytes）"
    );
    assert!(
        mixed_color_space_warning(
            Some(&json!([0.47, 0.353, 0.235])),
            Some(&json!(null)),
            linear,
        )
        .is_none(),
        "color_to 为 null 视同没给，不应触发"
    );
}

#[test]
fn default_linear_color_warning_only_for_default_float_linear() {
    use yanshi_render::color::ColorSpace;
    let note = default_linear_color_warning(Some(&json!([0.5, 0.2, 0.2])), None, None)
        .expect("不传空间 + 浮点色必须报 warning");
    assert!(
        note.contains("线性") && note.contains("更亮"),
        "文案必须同时说明线性直通与同值更亮：{note}"
    );
    assert!(
        note.contains("color_space=\"srgb\""),
        "文案必须给出显式 srgb 的出路：{note}"
    );
    assert!(
        default_linear_color_warning(None, Some(&json!([0.5, 0.2, 0.2])), None).is_some(),
        "color_to 浮点色在缺省下同样走线性，也应报"
    );
    assert!(
        default_linear_color_warning(Some(&json!([0.5, 0.2, 0.2])), None, Some(ColorSpace::Srgb))
            .is_none(),
        "显式 srgb 不应触发本 warning"
    );
    assert!(
        default_linear_color_warning(
            Some(&json!([0.5, 0.2, 0.2])),
            None,
            Some(ColorSpace::Linear)
        )
        .is_none(),
        "显式 linear 不应触发本 warning（显式即知情）"
    );
    assert!(
        default_linear_color_warning(Some(&json!([128, 51, 51])), None, None).is_none(),
        "字节色不是线性直通，不应触发"
    );
    assert!(
        default_linear_color_warning(Some(&json!({"r": 128, "g": 51, "b": 51})), None, None)
            .is_none(),
        "对象式恒为字节，不应触发"
    );
    assert!(
        default_linear_color_warning(Some(&json!("#803333")), None, None).is_none(),
        "hex 恒为字节，不应触发"
    );
    assert!(
        default_linear_color_warning(None, None, None).is_none(),
        "没给颜色时没有调用方颜色走线性，不应触发"
    );
}

#[test]
fn applied_echo_values_effective_space_with_explicit_param() {
    use yanshi_render::color::ColorSpace;
    let echo = |color: Value, space: Option<ColorSpace>| {
        applied_echo_values(true, 500, true, false, "doc-x", Some(&color), space)
            .get("color_space")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    assert_eq!(
        echo(json!([0.45, 0.38, 0.30]), Some(ColorSpace::Srgb)).as_deref(),
        Some("srgb_bytes"),
        "浮点数组 + 显式 srgb ⇒ srgb_bytes"
    );
    assert_eq!(
        echo(json!([0.45, 0.38, 0.30]), Some(ColorSpace::Linear)).as_deref(),
        Some("linear"),
        "浮点数组 + 显式 linear ⇒ linear"
    );
    assert_eq!(
        echo(json!([115, 97, 77]), Some(ColorSpace::Linear)).as_deref(),
        Some("linear"),
        "字节数组 + 显式 linear ⇒ linear（直通口径，分量 > 1 也不 reroute）"
    );
    assert_eq!(
        echo(json!("#73391F"), Some(ColorSpace::Srgb)).as_deref(),
        Some("hex"),
        "hex + 显式 srgb ⇒ 仍是 hex（hex 不受参数影响）"
    );
    assert_eq!(
        echo(
            json!({"r": 115, "g": 97, "b": 77}),
            Some(ColorSpace::Linear)
        )
        .as_deref(),
        Some("srgb_bytes"),
        "对象式 + 显式 linear ⇒ 仍是 srgb_bytes（对象式恒为字节）"
    );
    assert_eq!(
        echo(json!([0.45, 0.38, 0.30]), None).as_deref(),
        Some("linear"),
        "不传 ⇒ 量级切换推导（浮点 ⇒ linear）"
    );
}

#[test]
fn batch_watermark_fires_on_high_rss() {
    let reason = batch_watermark_reason_for(Some(4 * 1024 + 1), Some(8 * 1024));
    assert!(
        reason.as_deref().unwrap_or("").contains("RSS"),
        "RSS 超 4 GiB 应当触发：{reason:?}"
    );
}

#[test]
fn batch_watermark_fires_on_low_mem_available() {
    let reason = batch_watermark_reason_for(Some(100), Some(511));
    assert!(
        reason.as_deref().unwrap_or("").contains("可用内存"),
        "MemAvailable 低于 512MB 应当触发：{reason:?}"
    );
}

#[test]
fn batch_watermark_stays_quiet_within_limits() {
    assert_eq!(
        batch_watermark_reason_for(Some(100), Some(8 * 1024)),
        None,
        "两项都在限内时不应当触发"
    );
    assert_eq!(
        batch_watermark_reason_for(Some(4 * 1024), Some(512)),
        None,
        "恰好等于阈值时不应当触发"
    );
}

#[test]
fn batch_watermark_fails_open_when_unreadable() {
    assert_eq!(
        batch_watermark_reason_for(None, None),
        None,
        "两项都读不到时检查跳过（fail-open），不拦批次"
    );
    assert_eq!(
        batch_watermark_reason_for(None, Some(8 * 1024)),
        None,
        "RSS 读不到、内存充足时不应当触发"
    );
    assert!(
        batch_watermark_reason_for(None, Some(100)).is_some(),
        "RSS 读不到、内存不足时仍应当由另一项触发"
    );
}

#[test]
fn batch_rss_limit_defaults_to_4096_and_rejects_bad_values() {
    assert_eq!(
        parse_batch_rss_limit_mb(None),
        4 * 1024,
        "未设环境变量时水位缺省必须是 4096（旧硬编码值）"
    );
    assert_eq!(
        parse_batch_rss_limit_mb(Some("4096")),
        4 * 1024,
        "显式 4096 与缺省同值"
    );
    assert_eq!(
        parse_batch_rss_limit_mb(Some(" 8192 ")),
        8192,
        "首尾空白应当容忍"
    );
    assert_eq!(
        parse_batch_rss_limit_mb(Some("not-a-number")),
        4 * 1024,
        "解析失败应当回退缺省，而不是编一个会立刻触发的上限"
    );
    assert_eq!(
        parse_batch_rss_limit_mb(Some("0")),
        4 * 1024,
        "0 不是合法水位（会立刻触发），应当回退缺省"
    );
}

#[test]
fn batch_memory_pressure_level_tiers_at_boundaries() {
    assert_eq!(batch_memory_pressure_level(None, 4096), "unknown");
    assert_eq!(batch_memory_pressure_level(Some(0), 4096), "low");
    assert_eq!(batch_memory_pressure_level(Some(2047), 4096), "low");
    assert_eq!(batch_memory_pressure_level(Some(2048), 4096), "moderate");
    assert_eq!(batch_memory_pressure_level(Some(3071), 4096), "moderate");
    assert_eq!(batch_memory_pressure_level(Some(3072), 4096), "high");
    assert_eq!(batch_memory_pressure_level(Some(4095), 4096), "high");
    assert_eq!(batch_memory_pressure_level(Some(4096), 4096), "critical");
    assert_eq!(batch_memory_pressure_level(Some(5000), 4096), "critical");
    assert_eq!(batch_memory_pressure_level(Some(499), 1000), "low");
    assert_eq!(batch_memory_pressure_level(Some(500), 1000), "moderate");
    assert_eq!(batch_memory_pressure_level(Some(750), 1000), "high");
    assert_eq!(batch_memory_pressure_level(Some(1000), 1000), "critical");
    assert_eq!(batch_memory_pressure_level(Some(10), 0), "critical");
}

#[test]
fn batch_watermark_override_limit_takes_effect() {
    assert_eq!(
        batch_watermark_reason_for_limit(Some(2048), Some(8 * 1024), 4 * 1024),
        None,
        "RSS 2048 在缺省水位 4096 下不应当触发"
    );
    assert!(
        batch_watermark_reason_for_limit(Some(2048), Some(8 * 1024), 1024)
            .as_deref()
            .unwrap_or("")
            .contains("1024"),
        "同一 RSS 在覆盖水位 1024 下应当触发，且文案报的是覆盖后的水位：{:?}",
        batch_watermark_reason_for_limit(Some(2048), Some(8 * 1024), 1024)
    );
    assert_eq!(
        batch_watermark_reason_for_limit(Some(1024), Some(512), 1024),
        None,
        "恰好等于覆盖水位时不应当触发（`>`，不是 `>=`）"
    );
}

#[test]
fn batch_declares_slim_receipt_optional_boolean() {
    let spec = ALL_TOOLS
        .iter()
        .find(|tool| tool.name == "batch")
        .expect("batch 这个工具应当在清单里");
    let param = spec
        .params
        .iter()
        .find(|parameter| parameter.name == "slim_receipt")
        .expect("batch 必须声明 slim_receipt 参数");
    assert!(
        !param.required,
        "slim_receipt 必须是可选的（缺省 false，完整回执不变）"
    );
    assert!(
        matches!(param.kind, ParamKind::Boolean),
        "slim_receipt 必须是布尔参数，得到 {:?}",
        param.kind
    );
}

#[test]
fn batch_stroke_evidence_maps_brush_and_medium_receipts() {
    let brush = json!({
        "ok": true, "landed": true, "painted_pixels": 1000,
        "painted_pixels_clipped": 800, "ink_mass": 123456, "max_channel_delta": 178,
    });
    let entry = batch_stroke_evidence(0, "brush_stroke", &brush, false);
    assert_eq!(
        entry,
        json!({
            "index": 0, "tool": "brush_stroke", "ok": true, "landed": true,
            "painted_pixels_clipped": 800, "ink_mass": 123456, "max_channel_delta": 178,
        }),
        "brush 摘要应原样取四字段"
    );
    let medium = json!({
        "ok": true, "landed": true, "painted_pixels": 900,
        "ink_mass": 9999, "paint_delta": 106,
    });
    let entry = batch_stroke_evidence(1, "medium_stroke", &medium, false);
    assert_eq!(
        entry["painted_pixels_clipped"],
        json!(900),
        "medium 没有 painted_pixels_clipped ⇒ 回落到 painted_pixels"
    );
    assert_eq!(
        entry["max_channel_delta"],
        json!(106),
        "medium 没有 max_channel_delta ⇒ 回落到 paint_delta"
    );
    let shape = json!({"ok": true, "object_id": "s1"});
    assert_eq!(
        batch_stroke_evidence(2, "draw_shape", &shape, false),
        json!({"index": 2, "tool": "draw_shape", "ok": true}),
        "非笔触摘要不应编取证数字"
    );
    let failed = json!({
        "ok": false, "error_code": "reference_not_found",
        "retryable": false, "context": {"detail": "找不到 brush「x.myb」"},
    });
    let entry = batch_stroke_evidence(3, "brush_stroke", &failed, true);
    assert_eq!(entry["ok"], json!(false));
    assert_eq!(entry["error"], failed, "失败摘要的 error 应是完整渲染错误");
    let sparse = json!({"ok": true, "painted_pixels": 5});
    let entry = batch_stroke_evidence(4, "brush_stroke", &sparse, false);
    assert!(entry["landed"].is_null(), "缺 landed ⇒ null，不编 false");
    assert_eq!(entry["painted_pixels_clipped"], json!(5));
    assert!(entry["ink_mass"].is_null(), "缺 ink_mass ⇒ null，不编 0");
    assert!(
        entry["max_channel_delta"].is_null(),
        "缺 delta ⇒ null，不编 0"
    );
}

#[test]
fn draw_text_position_accepts_both_array_and_dict() {
    assert_eq!(parse_position(&json!([100.0, 200.0])), (100.0, 200.0));
    assert_eq!(
        parse_position(&json!({"x": 100.0, "y": 200.0})),
        (100.0, 200.0)
    );
    assert_eq!(parse_position(&json!({"x": 100.0})), (100.0, 0.0));
    assert_eq!(parse_position(&json!([100.0])), (100.0, 0.0));
    assert_eq!(parse_position(&json!("nope")), (0.0, 0.0));
    assert_eq!(parse_position(&json!(42)), (0.0, 0.0));
}

fn attempt_record(doc_id: &str, created: u64) -> AttemptRecord {
    AttemptRecord {
        doc_id: doc_id.to_owned(),
        layer_id: "layer_1".to_owned(),
        brush: "round".to_owned(),
        x0: 0,
        y0: 0,
        width: 1,
        height: 1,
        rgba: Vec::new(),
        painted: 0,
        label: None,
        status: "pending",
        params: json!({}),
        created,
    }
}

#[test]
fn attempt_eviction_removes_the_oldest_of_the_same_document_only() {
    let mut map = std::collections::HashMap::new();
    for (id, created) in [("a1", 1u64), ("a2", 2), ("a3", 3), ("a4", 4)] {
        map.insert(id.to_owned(), attempt_record("doc_a", created));
    }
    map.insert("b0".to_owned(), attempt_record("doc_b", 0));
    let evicted = evict_attempts_over_cap(&mut map, "doc_a", 2);
    assert_eq!(
        evicted,
        vec!["a1".to_owned(), "a2".to_owned()],
        "淘汰最旧的两条"
    );
    assert!(
        map.contains_key("a3") && map.contains_key("a4"),
        "新记录必须留下"
    );
    assert!(map.contains_key("b0"), "别的文档不许被挤掉");
    let left = map
        .values()
        .filter(|record| record.doc_id == "doc_a")
        .count();
    assert_eq!(evicted.len() + left, 4, "淘汰与留存必须覆盖全部记录");
    let mut exact = std::collections::HashMap::new();
    for (id, created) in [("a1", 1u64), ("a2", 2)] {
        exact.insert(id.to_owned(), attempt_record("doc_a", created));
    }
    assert!(
        evict_attempts_over_cap(&mut exact, "doc_a", 2).is_empty(),
        "等于上限时不该淘汰"
    );
    assert_eq!(exact.len(), 2);
}

#[test]
fn attempt_log_keeps_only_the_newest_lines() {
    let dir = std::env::temp_dir().join(format!("yanshi-attempt-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("log.jsonl");
    let body: String = (1..=6).map(|n| format!("line-{n}\n")).collect();
    std::fs::write(&log, &body).unwrap();
    prune_attempt_log(&dir, 4);
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "line-3\nline-4\nline-5\nline-6\n",
        "截断必须保留最新的行，而不是最旧的"
    );
    std::fs::write(&log, "line-1\nline-2\n").unwrap();
    prune_attempt_log(&dir, 4);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "line-1\nline-2\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn attempt_cleanup_removes_only_directories_older_than_the_retention() {
    let root = std::env::temp_dir().join(format!("yanshi-attempt-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let stale = root.join("doc_stale");
    let fresh = root.join("doc_fresh");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::create_dir_all(&fresh).unwrap();
    let stale_file = stale.join("log.jsonl");
    std::fs::write(&stale_file, "old\n").unwrap();
    let old =
        std::time::SystemTime::now() - std::time::Duration::from_secs(ATTEMPT_RETENTION_SECS + 60);
    std::fs::File::options()
        .write(true)
        .open(&stale_file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    std::fs::write(fresh.join("log.jsonl"), "new\n").unwrap();
    let removed = cleanup_attempt_dirs_older_than(
        &root,
        std::time::Duration::from_secs(ATTEMPT_RETENTION_SECS),
    );
    assert_eq!(removed, 1, "只删过期的那个目录");
    assert!(!stale.exists(), "过期目录必须删掉");
    assert!(
        fresh.exists(),
        "新鲜目录必须留着——删光会打破 list_attempts 的跨重启承诺"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn revoke_token_is_owner_only_and_reports_unknown_tokens() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_revoke", 16, 16),
            "test:1",
            "s",
        )
        .unwrap();
    let token = workspace
        .issue_token("doc_revoke", "test:2", crate::token::Role::Viewer)
        .unwrap()
        .0;
    let mut ctx = ToolContext::new(&mut workspace, "doc_revoke", "test:1", "s");
    ctx.role = crate::token::Role::Editor;
    let err = write_revoke_token(&mut ctx, &json!({"token": token.as_str()})).unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    ctx.role = crate::token::Role::Owner;
    let value = write_revoke_token(&mut ctx, &json!({"token": token.as_str()})).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["revoked"], true);
    assert_eq!(value["remaining_tokens"], 0);
    let err = write_revoke_token(&mut ctx, &json!({"token": token.as_str()})).unwrap_err();
    assert_eq!(err.code, ErrorCode::ReferenceNotFound);
    let err = write_revoke_token(&mut ctx, &json!({"token": "short"})).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[test]
fn create_layer_stops_at_the_per_document_cap() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_cap", 16, 16),
            "test:1",
            "s",
        )
        .unwrap();
    let mut ctx = ToolContext::new(&mut workspace, "doc_cap", "test:1", "s");
    let initial = ctx
        .workspace
        .document("doc_cap")
        .map(|document| document.state().alive_layers().len())
        .unwrap();
    assert!(initial >= 1, "新建文档应至少有一个初始图层，实测 {initial}");
    for index in 0..(MAX_LAYERS_PER_DOC - initial) {
        write_create_layer(&mut ctx, &json!({ "layer_id": format!("L{index}") }))
            .unwrap_or_else(|err| panic!("第 {index} 个图层应允许：{err}"));
    }
    let err = write_create_layer(&mut ctx, &json!({ "layer_id": "L_overflow" })).unwrap_err();
    assert_eq!(err.code, ErrorCode::PreconditionFailed);
    assert!(format!("{err}").contains("上限"), "错误要说清上限：{err}");
    let reused =
        write_create_layer(&mut ctx, &json!({ "layer_id": "L0", "if_exists": "reuse" })).unwrap();
    assert_eq!(reused["reused"], true);
    write_delete_layer(&mut ctx, &json!({ "layer_id": "L0" })).unwrap();
    let replaced = write_create_layer(&mut ctx, &json!({ "layer_id": "L_replacement" })).unwrap();
    assert_eq!(replaced["ok"], true);
    let err = write_create_layer(&mut ctx, &json!({ "layer_id": "L_overflow_2" })).unwrap_err();
    assert_eq!(err.code, ErrorCode::PreconditionFailed);
}

#[test]
fn smudge_budget_model_splits_the_calibration_anchors() {
    use super::tools_brush::smudge_stroke_cost_ms;
    let inside = smudge_stroke_cost_ms(2800.0, 150.0);
    assert!(
        inside < super::tools_brush::SMUDGE_BUDGET_MS,
        "size 300 应当在预算内（预测 {inside:.0} ms）"
    );
    let outside = smudge_stroke_cost_ms(4240.0, 325.0);
    assert!(
        outside > super::tools_brush::SMUDGE_BUDGET_MS,
        "size 650 应当超预算（预测 {outside:.0} ms）"
    );
    assert!(smudge_stroke_cost_ms(2800.0, 150.0) < smudge_stroke_cost_ms(2800.0, 151.0));
    assert!(smudge_stroke_cost_ms(2800.0, 150.0) < smudge_stroke_cost_ms(2801.0, 150.0));
}

#[test]
fn smudge_split_plan_calibrated_to_new_reach_cap_512() {
    use super::tools_brush::{
        brush_points_path_len_px, smudge_split_plan, smudge_split_segment_limit_px,
        smudge_stroke_cost_ms, split_dtimes_by_arclength, split_points_by_arclength,
        SMUDGE_BUDGET_MS, SMUDGE_COST_PER_PX3_MS, SMUDGE_SPLIT_SAFETY,
    };
    assert_eq!(
        yanshi_render::MAX_EFFECT_PADDING,
        512,
        "期 2 已把区域外扩上限从 128 放宽到 512"
    );
    let limit = smudge_split_segment_limit_px(130.0);
    assert!(
        (limit - 4565.0).abs() < 2.0,
        "段长上限应当约 4565px（实测 {limit:.1}）"
    );
    let plan = smudge_split_plan(9382.0, 130.0).expect("报告量级必须拆分");
    assert_eq!(plan.segments, 3, "9382 ÷ 4565 向上取整是 3 段");
    let seg_cost = smudge_stroke_cost_ms(9382.0 / 3.0, 130.0);
    assert!(
        seg_cost <= SMUDGE_BUDGET_MS * SMUDGE_SPLIT_SAFETY + 1.0,
        "每段成本应当 ≤ 预算 × 0.9（实测 {seg_cost:.0} ms）"
    );
    assert!(smudge_split_plan(2800.0, 150.0).is_none());
    let at_budget = SMUDGE_BUDGET_MS / (130.0 * 130.0 * SMUDGE_COST_PER_PX3_MS);
    assert!(smudge_split_plan(at_budget * 0.999, 130.0).is_none());
    assert_eq!(
        smudge_split_plan(at_budget * 1.01, 130.0).map(|p| p.segments),
        Some(2)
    );
    assert!(smudge_split_plan(400_000.0, 130.0).is_none());
    assert!(smudge_split_plan(10_000.0, 1000.0).is_none());
    let points = vec![
        (0.0, 0.0, 0.5),
        (100.0, 0.0, 0.5),
        (100.0, 100.0, 1.0),
        (200.0, 100.0, 0.5),
    ];
    let segs = split_points_by_arclength(&points, 3);
    assert_eq!(segs.len(), 3);
    assert_eq!(segs[0].last(), segs[1].first(), "相邻段必须共享接点");
    assert_eq!(segs[1].last(), segs[2].first(), "相邻段必须共享接点");
    assert_eq!(segs[0], vec![(0.0, 0.0, 0.5), (100.0, 0.0, 0.5)]);
    assert_eq!(segs[1], vec![(100.0, 0.0, 0.5), (100.0, 100.0, 1.0)]);
    assert_eq!(segs[2], vec![(100.0, 100.0, 1.0), (200.0, 100.0, 0.5)]);
    let total: f64 = segs.iter().map(|s| brush_points_path_len_px(s)).sum();
    assert!(
        (total - 300.0).abs() < 1e-9,
        "各段弧长之和应当等于总长（{total}）"
    );
    let line = vec![(0.0, 0.0, 0.0), (200.0, 0.0, 1.0)];
    let halves = split_points_by_arclength(&line, 2);
    assert_eq!(halves[0].last(), Some(&(100.0, 0.0, 0.5)));
    assert_eq!(halves[1].first(), Some(&(100.0, 0.0, 0.5)));
    assert!(split_dtimes_by_arclength(&line, &[0.0], 2).is_none());
    let times = split_dtimes_by_arclength(&line, &[0.0, 2.0], 2).unwrap();
    assert_eq!(times[0].last(), Some(&1.0));
    assert_eq!(times[1].first(), Some(&1.0));
}

#[test]
fn smudge_reach_uses_drag_plus_radius_plus_two_against_cap_512() {
    use super::tools_brush::smudge_reach_px;
    use hokusai::BrushSetting;
    let mut brush = hokusai::Brush::default();
    brush.set(BrushSetting::Smudge, hokusai::SettingValue::constant(1.0));
    brush.set(
        BrushSetting::SmudgeLength,
        hokusai::SettingValue::constant(0.5),
    );
    brush.set(
        BrushSetting::Radius,
        hokusai::SettingValue::constant(libm::log(100.0) as f32),
    );
    let reach = smudge_reach_px(&brush).expect("涂抹笔必有可达量");
    assert!(
        (reach - 152.0).abs() < 1e-3,
        "可达量应当是 152px（实测 {reach}）"
    );
    assert!(reach <= yanshi_render::MAX_EFFECT_PADDING as f64);
    brush.set(BrushSetting::Smudge, hokusai::SettingValue::constant(0.0));
    assert!(smudge_reach_px(&brush).is_none());
    let mut big = hokusai::Brush::default();
    big.set(BrushSetting::Smudge, hokusai::SettingValue::constant(1.0));
    big.set(
        BrushSetting::SmudgeLength,
        hokusai::SettingValue::constant(0.5),
    );
    big.set(
        BrushSetting::Radius,
        hokusai::SettingValue::constant(libm::log(500.0) as f32),
    );
    assert!(
        smudge_reach_px(&big).unwrap() > 512.0,
        "半径 500 的涂抹笔可达量必须超 512"
    );
}

#[test]
fn smudge_step_amount_normalises_per_dab_interval() {
    use super::tools_brush::smudge_step_amount;
    use hokusai::BrushSetting;
    let mut brush = hokusai::Brush::default();
    brush.set(
        BrushSetting::DabsPerActualRadius,
        hokusai::SettingValue::constant(2.0),
    );
    brush.set(
        BrushSetting::DabsPerBasicRadius,
        hokusai::SettingValue::constant(6.0),
    );
    let step = smudge_step_amount(0.3, 150.0, &brush);
    assert!(
        (step - 0.0372).abs() < 0.001,
        "水彩 size 300 的每步量应当约 0.0372（实测 {step}）"
    );
    let cumulative = 1.0 - (1.0 - step).powf(18.75 / 2.0);
    assert!(
        (cumulative - 0.3).abs() < 1e-9,
        "每间距累计必须恰为一名义量 0.3（实测 {cumulative}）"
    );
    assert_eq!(smudge_step_amount(0.0, 150.0, &brush), 0.0);
    assert_eq!(smudge_step_amount(1.0, 150.0, &brush), 1.0);
    let mut no_dabs = hokusai::Brush::default();
    no_dabs.set(
        BrushSetting::DabsPerActualRadius,
        hokusai::SettingValue::constant(0.0),
    );
    no_dabs.set(
        BrushSetting::DabsPerBasicRadius,
        hokusai::SettingValue::constant(0.0),
    );
    assert_eq!(smudge_step_amount(0.3, 150.0, &no_dabs), 0.3);
}

#[test]
fn radius_evaluated_value_reads_the_brush_radius_curves() {
    use hokusai::BrushSetting;
    let mut brush = hokusai::Brush::default();
    let mut smudge = hokusai::SettingValue::constant(0.3);
    let mut smudge_map = hokusai::InputMapping::new(hokusai::BrushInput::BrushRadius);
    smudge_map.points = vec![(1.0, 0.65), (2.89, 0.65), (3.91, 0.0), (6.0, 0.0)];
    smudge.inputs.push(smudge_map);
    brush.set(BrushSetting::Smudge, smudge);
    let mut length = hokusai::SettingValue::constant(0.03);
    let mut length_map = hokusai::InputMapping::new(hokusai::BrushInput::BrushRadius);
    length_map.points = vec![(1.0, 0.07), (2.89, 0.07), (3.91, 0.0), (6.0, 0.0)];
    length.inputs.push(length_map);
    brush.set(BrushSetting::SmudgeLength, length);
    brush.set(BrushSetting::Radius, hokusai::SettingValue::constant(2.89));
    let small_amount = super::radius_evaluated_value(&brush, BrushSetting::Smudge);
    assert!(
        (small_amount - 0.95).abs() < 1e-6,
        "size 36 的涂抹量应当是 0.95（实测 {small_amount}）"
    );
    let small_length = super::radius_evaluated_value(&brush, BrushSetting::SmudgeLength);
    assert!(
        (small_length - 0.10).abs() < 1e-6,
        "size 36 的拖曳长度应当是 0.10（实测 {small_length}）"
    );
    brush.set(
        BrushSetting::Radius,
        hokusai::SettingValue::constant(libm::log(150.0) as f32),
    );
    let large_amount = super::radius_evaluated_value(&brush, BrushSetting::Smudge);
    assert!(
        (large_amount - 0.30).abs() < 1e-6,
        "size 300 的涂抹量应当是 0.30（实测 {large_amount}）"
    );
    let large_length = super::radius_evaluated_value(&brush, BrushSetting::SmudgeLength);
    assert!(
        (large_length - 0.03).abs() < 1e-6,
        "size 300 的拖曳长度应当是 0.03（实测 {large_length}）"
    );
    let plain = hokusai::Brush::default();
    let plain_base = f64::from(plain.get(BrushSetting::SmudgeLength).base_value);
    assert_eq!(
        super::radius_evaluated_value(&plain, BrushSetting::SmudgeLength),
        plain_base
    );
}

#[test]
fn delta_distribution_quantiles_follow_the_documented_rule() {
    let mut hist = [0u32; 256];
    for slot in hist.iter_mut().skip(1).take(10) {
        *slot = 1;
    }
    let dist = delta_distribution(&hist);
    assert_eq!(dist.median, 5, "累计 ≥ 5 的最小 d 是 5");
    assert_eq!(dist.p90, 9, "累计 ≥ 9 的最小 d 是 9");
    assert_eq!(dist.p99, 10, "累计 ≥ 9.9 的最小 d 是 10");
    assert_eq!(dist.changed_pixels, 10);
    let mut hist = [0u32; 256];
    hist[1] = 5;
    let dist = delta_distribution(&hist);
    assert_eq!((dist.median, dist.p90, dist.p99), (1, 1, 1));
    assert_eq!(dist.changed_pixels, 5);
    let mut hist = [0u32; 256];
    hist[255] = 1;
    let dist = delta_distribution(&hist);
    assert_eq!((dist.median, dist.p90, dist.p99), (255, 255, 255));
    assert_eq!(dist.changed_pixels, 1);
    let dist = delta_distribution(&[0u32; 256]);
    assert_eq!((dist.median, dist.p90, dist.p99), (0, 0, 0));
    assert_eq!(dist.changed_pixels, 0);
}

#[test]
fn reads_canvas_counts_curve_driven_smudge() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/brushes/");
    let wet_text =
        std::fs::read_to_string(format!("{root}wet_round.myb")).expect("读不到 wet_round.myb");
    let wet = hokusai::myb::from_str(&wet_text).expect("解析 wet_round.myb 失败");
    assert_eq!(
        wet.get(hokusai::BrushSetting::Smudge).base_value,
        0.0,
        "本测试的前提是 wet_round 的 smudge 只靠曲线驱动"
    );
    assert!(
        !wet.get(hokusai::BrushSetting::Smudge).inputs.is_empty(),
        "本测试的前提是 wet_round 的 smudge 带输入曲线"
    );
    assert!(
        super::brush_reads_the_canvas(&wet),
        "曲线驱动的涂抹也必须喂底图（修前这里是 false，即红）"
    );
    let dry_text =
        std::fs::read_to_string(format!("{root}dry_brush.myb")).expect("读不到 dry_brush.myb");
    let dry = hokusai::myb::from_str(&dry_text).expect("解析 dry_brush.myb 失败");
    assert!(
        !super::brush_reads_the_canvas(&dry),
        "不涂抹的笔刷仍不读画布"
    );
    let knife_text =
        std::fs::read_to_string(format!("{root}ramon-Knife.myb")).expect("读不到 ramon-Knife.myb");
    let knife = hokusai::myb::from_str(&knife_text).expect("解析 ramon-Knife.myb 失败");
    assert!(
        super::brush_reads_the_canvas(&knife),
        "base 驱动的涂抹笔刷保持读画布"
    );
    let round_text = std::fs::read_to_string(format!("{root}Round.myb")).expect("读不到 Round.myb");
    let round = hokusai::myb::from_str(&round_text).expect("解析 Round.myb 失败");
    assert_eq!(
        round.get(hokusai::BrushSetting::Smudge).base_value,
        0.0,
        "本测试的前提是 Round 的 smudge 只靠曲线驱动"
    );
    assert!(
        !round.get(hokusai::BrushSetting::Smudge).inputs.is_empty(),
        "本测试的前提是 Round 的 smudge 带输入曲线"
    );
    assert!(
        !super::brush_reads_the_canvas(&round),
        "永不为正的 smudge 曲线不读画布（否则纯红存成粉色）"
    );
}
#[test]
fn extend_short_path_geometry() {
    let path_len = |points: &[(f64, f64, f64)]| -> f64 {
        points
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .sum()
    };
    let short = vec![(0.0, 0.0, 1.0), (3.0, 4.0, 1.0)];
    let extended = extend_short_path(&short, 45.66, 68.49).expect("5px < 间距，必须延长");
    assert_eq!(extended[0], (0.0, 0.0, 1.0), "起笔处不动");
    assert!(
        (path_len(&extended) - 68.49).abs() < 1e-6,
        "延长后总长 = 目标值"
    );
    assert!((extended[2].0 - 41.094).abs() < 1e-6 && (extended[2].1 - 54.792).abs() < 1e-6);
    let below = vec![(0.0, 0.0, 1.0), (30.0, 40.0, 1.0)];
    assert!(
        extend_short_path(&below, 50.5, 75.75).is_some(),
        "50 < 50.5，必须延长"
    );
    assert!(
        extend_short_path(&below, 50.0, 75.0).is_none(),
        "等于间距不延长"
    );
    let normal = vec![(0.0, 0.0, 1.0), (200.0, 0.0, 1.0)];
    assert!(
        extend_short_path(&normal, 45.66, 68.49).is_none(),
        "正常路径不动"
    );
    let single = vec![(7.0, 9.0, 0.5)];
    let extended = extend_short_path(&single, 45.66, 68.49).expect("单点必须延长");
    assert_eq!(extended, vec![(7.0, 9.0, 0.5), (75.49, 9.0, 0.5)]);
    let zero = vec![(5.0, 5.0, 1.0), (5.0, 5.0, 1.0), (5.0, 5.0, 1.0)];
    let extended = extend_short_path(&zero, 45.66, 68.49).expect("零长点列必须延长");
    assert_eq!(extended.last().copied(), Some((73.49, 5.0, 1.0)));
    let trailing_dup = vec![(0.0, 0.0, 1.0), (30.0, 40.0, 1.0), (30.0, 40.0, 1.0)];
    let extended = extend_short_path(&trailing_dup, 60.0, 90.0).expect("末段零长仍须延长");
    assert!((path_len(&extended) - 90.0).abs() < 1e-6);
    assert!((extended.last().unwrap().0 - 54.0).abs() < 1e-6);
    assert!((extended.last().unwrap().1 - 72.0).abs() < 1e-6);
    assert!(extend_short_path(&[], 45.66, 68.49).is_none());
    assert!(extend_short_path(&short, f64::NAN, 68.49).is_none());
    assert!(
        extend_short_path(&short, 45.66, 40.0).is_none(),
        "目标 < 触发是非法的"
    );
}

#[test]
fn short_stroke_extension_lands_at_least_one_dab() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/brushes/");
    let text =
        std::fs::read_to_string(format!("{root}100%_Opaque.myb")).expect("读不到测试用 .myb");
    let mut brush = hokusai::myb::from_str(&text).expect("解析 .myb 失败");
    brush.set(
        hokusai::BrushSetting::Radius,
        hokusai::SettingValue::constant(libm::log(200.0) as f32),
    );
    brush
        .get_mut(hokusai::BrushSetting::DabsPerSecond)
        .base_value = 0.0;
    let dpar = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerActualRadius)
            .base_value,
    );
    let dpbr = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerBasicRadius)
            .base_value,
    );
    let spacing = 200.0 / (dpar + dpbr);
    let points: Vec<(f64, f64, f64)> = vec![(100.0, 100.0, 1.0), (103.0, 103.0, 1.0)];
    let stamp = |points: &[(f64, f64, f64)]| -> usize {
        let mut state = hokusai::BrushState::default();
        let mut surface = hokusai::tile_mem::MemSurface::new();
        let mut previous = None;
        super::stamp_stroke_from(
            &brush,
            &mut state,
            &mut surface,
            points,
            &mut previous,
            &[],
            super::tools_brush::BrushSensors::default(),
            false,
        );
        let region = super::PaintRegion::from_bounds((0, 0, 399, 399, 400, 400));
        let (rgba, _) = super::read_surface_region(&surface, region);
        rgba.chunks_exact(4)
            .filter(|px| px.iter().any(|byte| *byte != 0))
            .count()
    };
    assert_eq!(
        stamp(&points),
        0,
        "原 4.2px 路径撑不满间距，必须 0 像素（否则本测试的前提不成立）"
    );
    let extended = extend_short_path(&points, spacing, spacing * 1.5).expect("短路径必须延长");
    let painted = stamp(&extended);
    assert!(
        painted > 0,
        "延长到 1.5× 间距后至少落一枚 dab ⇒ 像素必须 > 0，实测 {painted}"
    );
}

#[test]
fn fully_opaque_stroke_reads_back_alpha_255() {
    use hokusai::TiledSurface;
    let mut direct = hokusai::tile_mem::MemSurface::new();
    let tile = direct.tile_request_start(0, 0);
    tile[10][10] = [2560, 7680, 23040, 32768];
    direct.tile_request_end(0, 0);
    let region = super::PaintRegion::from_bounds((0, 0, 64, 64, 64, 64));
    let (rgba, painted) = super::read_surface_region(&direct, region);
    let at = (10 * 64 + 10) * 4;
    assert_eq!(
        rgba[at + 3],
        255,
        "满不透明 tile 像素读回 alpha 必须为 255，实测 {}",
        rgba[at + 3]
    );
    for (channel, expected) in [(0, 20), (1, 60), (2, 180)] {
        assert!(
            (rgba[at + channel] as i32 - expected).abs() <= 1,
            "满不透明 tile 像素读回通道 {channel} 必须为 {expected}±1，实测 {}",
            rgba[at + channel]
        );
    }
    assert_eq!(
        painted, 1,
        "只写了一个像素，painted 必须为 1，实测 {painted}"
    );
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/brushes/");
    let text =
        std::fs::read_to_string(format!("{root}100%_Opaque.myb")).expect("读不到测试用 .myb");
    let mut brush = hokusai::myb::from_str(&text).expect("解析 .myb 失败");
    brush.set(
        hokusai::BrushSetting::Radius,
        hokusai::SettingValue::constant(libm::log(50.0) as f32),
    );
    brush
        .get_mut(hokusai::BrushSetting::DabsPerSecond)
        .base_value = 0.0;
    let points: Vec<(f64, f64, f64)> = (0..20)
        .map(|i| (50.0 + i as f64 * 8.0, 100.0, 1.0))
        .collect();
    let mut state = hokusai::BrushState::default();
    let mut surface = hokusai::tile_mem::MemSurface::new();
    let mut previous = None;
    super::stamp_stroke_from(
        &brush,
        &mut state,
        &mut surface,
        &points,
        &mut previous,
        &[],
        super::tools_brush::BrushSensors::default(),
        false,
    );
    let region = super::PaintRegion::from_bounds((0, 0, 256, 160, 256, 160));
    let (rgba, _) = super::read_surface_region(&surface, region);
    let nonzero = rgba
        .chunks_exact(4)
        .filter(|px| px.iter().any(|byte| *byte != 0))
        .count();
    assert!(nonzero > 0, "满压落墨后非零像素必须 > 0，实测 {nonzero}");
    let center = (100 * 256 + 100) * 4;
    assert_eq!(
        rgba[center + 3],
        255,
        "笔迹中心像素 (100,100) 读回 alpha 必须为 255，实测 {}（修前满值回绕成 0 时本条红）",
        rgba[center + 3]
    );
}

#[test]
fn release_and_reopen_document_roundtrip() {
    let root = std::env::temp_dir().join(format!("yanshi-release-reopen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut workspace =
        Workspace::with_file_store(&root, crate::document::DocumentSettings::default()).unwrap();
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_rr", 64, 48),
            "test:1",
            "s",
        )
        .unwrap();
    {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_create_layer(&mut ctx, &json!({"layer_id": "p", "name": "p"})).unwrap();
    }
    let bbox = yanshi_core::Bbox::new(0.0, 0.0, 64.0, 48.0);
    let (atoms_before, head_before) = {
        let document = workspace.document("doc_rr").unwrap();
        assert_eq!((document.state().width, document.state().height), (64, 48));
        (document.atom_count(), document.head_seq())
    };
    let render_before = workspace.render_region("doc_rr", bbox).unwrap().blob_hash;
    assert!(atoms_before >= 1, "建层原子必须已落下，实测 {atoms_before}");
    let released = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_release_document(&mut ctx, &json!({"document_id": "doc_rr"})).unwrap()
    };
    assert_eq!(released["closed"], json!(true));
    assert_eq!(released["persisted"], json!(true));
    assert_eq!(released["deleted"], json!(false));
    assert!(workspace.document("doc_rr").is_none());
    let released_again = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_release_document(&mut ctx, &json!({"document_id": "doc_rr"})).unwrap()
    };
    assert_eq!(released_again["closed"], json!(false));
    assert_eq!(released_again["persisted"], json!(true));
    let reopened = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_reopen_document(&mut ctx, &json!({"document_id": "doc_rr"})).unwrap()
    };
    assert_eq!(reopened["opened"], json!(true));
    assert_eq!(reopened["reopened"], json!(true));
    assert_eq!(reopened["width"], json!(64));
    assert_eq!(reopened["height"], json!(48));
    assert_eq!(reopened["atoms"], json!(atoms_before));
    assert_eq!(reopened["head_seq"], json!(head_before));
    let preview_after = workspace.render_region("doc_rr", bbox).unwrap();
    assert_eq!(
        preview_after.blob_hash, render_before,
        "重开后整幅渲染哈希必须与关闭前一致（内容寻址，哈希等即 PNG 等）"
    );
    let reopened_again = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_reopen_document(&mut ctx, &json!({"document_id": "doc_rr"})).unwrap()
    };
    assert_eq!(reopened_again["reopened"], json!(false));
    let err = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_release_document(&mut ctx, &json!({"document_id": "doc_nope"})).unwrap_err()
    };
    assert_eq!(err.code, ErrorCode::ReferenceNotFound);
    let err = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_rr", "test:1", "s");
        write_reopen_document(&mut ctx, &json!({"document_id": "doc_nope"})).unwrap_err()
    };
    assert_eq!(err.code, ErrorCode::ReferenceNotFound);
    assert!(!workspace.document_exists("doc_nope"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn release_and_reopen_document_via_registry() {
    let root =
        std::env::temp_dir().join(format!("yanshi-release-reopen-reg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut workspace =
        Workspace::with_file_store(&root, crate::document::DocumentSettings::default()).unwrap();
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_rg", 32, 32),
            "test:1",
            "s",
        )
        .unwrap();
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, "doc_rg", "test:1", "s");
    let missing = registry.call(&mut ctx, "release_document", &json!({}));
    assert_eq!(missing["ok"], json!(false));
    assert_eq!(missing["error_code"], json!("invalid_argument"));
    let released = registry.call(
        &mut ctx,
        "release_document",
        &json!({"document_id": "doc_rg"}),
    );
    assert_eq!(released["ok"], json!(true));
    assert_eq!(released["closed"], json!(true));
    assert_eq!(released["persisted"], json!(true));
    ctx.role = crate::token::Role::Viewer;
    let denied = registry.call(
        &mut ctx,
        "reopen_document",
        &json!({"document_id": "doc_rg"}),
    );
    assert_eq!(denied["ok"], json!(false));
    assert_eq!(denied["error_code"], json!("permission_denied"));
    ctx.role = crate::token::Role::Owner;
    let reopened = registry.call(
        &mut ctx,
        "reopen_document",
        &json!({"document_id": "doc_rg"}),
    );
    assert_eq!(reopened["ok"], json!(true));
    assert_eq!(reopened["reopened"], json!(true));
    assert_eq!(reopened["width"], json!(32));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn estimated_memory_bytes_uses_per_atom_average_not_180() {
    let avg_small = (30u64 * 1_024 * 1_024) / 201;
    assert_eq!(avg_small, 156503, "探针 avg 复算必须一致，否则测试前提已变");
    let est_small = super::estimate_memory_bytes(Some(30), avg_small, 201, 200);
    assert_eq!(est_small, 156503 * 201, "estimated 必须等于 avg × 原子数");
    assert_eq!(est_small, 31_457_103);
    assert_ne!(
        est_small, 36_000,
        "旧 180 常量口径必须被改掉（变异：改回 180 即红）"
    );
    assert!(
        est_small > 1_000_000,
        "201 原子文档的内存估计必须上 MB 量级，实测 {est_small}"
    );
    let rss_bytes_small = 30u64 * 1_024 * 1_024;
    assert!(rss_bytes_small >= est_small);
    assert!(
        rss_bytes_small - est_small < 201,
        "截断误差必须小于原子数，实测 {}",
        rss_bytes_small - est_small
    );
    let avg_large = (2824u64 * 1_024 * 1_024) / 12_098;
    assert_eq!(avg_large, 244765, "探针 avg 复算必须一致，否则测试前提已变");
    let est_large = super::estimate_memory_bytes(Some(2824), avg_large, 12_098, 12_097);
    assert_eq!(est_large, 244765 * 12_098);
    let rss_bytes_large = 2824u64 * 1_024 * 1_024;
    assert!(rss_bytes_large >= est_large);
    assert!(
        rss_bytes_large - est_large < 12_098,
        "大档截断误差必须小于原子数，实测 {}",
        rss_bytes_large - est_large
    );
}

#[test]
fn estimated_memory_bytes_small_doc_falls_back_to_rss_bytes() {
    let est = super::estimate_memory_bytes(Some(11), 0, 2, 2);
    assert_eq!(est, 11 * 1_024 * 1_024);
    let est_no_proc = super::estimate_memory_bytes(None, 0, 50, 49);
    assert_eq!(est_no_proc, 49 * 180);
}

#[test]
fn ms_per_stroke_avg_formula_and_zero() {
    assert_eq!(super::ms_per_stroke_avg(10.0, 4), 2.5);
    assert!(
        (super::ms_per_stroke_avg(10.0, 3) - 3.333).abs() < 1e-9,
        "10/3 应 3 位小数舍入为 3.333，实测 {}",
        super::ms_per_stroke_avg(10.0, 3)
    );
    assert_eq!(
        super::ms_per_stroke_avg(5.0, 0),
        0.0,
        "0 笔时字段取 0.0（不可判），不是缺失、不是 NaN"
    );
    assert_eq!(super::ms_per_stroke_avg(0.0, 5), 0.0);
}

fn budget_fields_setup(doc_id: &str) -> super::Workspace {
    let mut workspace = super::Workspace::in_memory(crate::document::DocumentSettings::default())
        .with_assets_dir(Some(std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets"
        ))));
    workspace
        .create_document(
            crate::document::NewDocument::new(doc_id, 300, 300),
            "test:1",
            "s",
        )
        .expect("建测试文档");
    workspace
}

#[test]
fn describe_canvas_receipt_carries_ms_per_stroke_avg() {
    let mut workspace = budget_fields_setup("budget_describe_doc");
    let registry = super::ToolRegistry::full();
    let mut ctx = super::ToolContext::new(&mut workspace, "budget_describe_doc", "test:1", "s");
    let response = registry.call(&mut ctx, "describe_canvas", &json!({}));
    assert_eq!(response["ok"], json!(true), "describe 应成功：{response}");
    let total_ms = response["timings"]["total_ms"]
        .as_f64()
        .expect("describe 回执须带 timings.total_ms");
    let atoms = response["counts"]["atoms"]
        .as_u64()
        .expect("describe 回执须带 counts.atoms");
    let avg = response["ms_per_stroke_avg"]
        .as_f64()
        .expect("describe 回执须带 ms_per_stroke_avg");
    if atoms == 0 {
        assert_eq!(avg, 0.0, "0 原子时字段取 0.0：{response}");
    } else {
        assert!(
            (avg * atoms as f64 - total_ms).abs() <= 0.001 * atoms as f64 + 1e-9,
            "字段值须等于 total_ms/atoms（3 位小数舍入容差内）：avg={avg} atoms={atoms} total_ms={total_ms}"
        );
    }
    let other = registry.call(&mut ctx, "get_document", &json!({}));
    assert_eq!(other["ok"], json!(true), "get_document 应成功：{other}");
    assert!(
        other.get("ms_per_stroke_avg").is_none(),
        "非目标工具的回执不许带该字段：{other}"
    );
}

#[test]
fn batch_receipt_carries_ms_per_stroke_avg() {
    let mut workspace = budget_fields_setup("budget_batch_doc");
    let registry = super::ToolRegistry::full();
    let mut ctx = super::ToolContext::new(&mut workspace, "budget_batch_doc", "test:1", "s");
    let created = registry.call(
        &mut ctx,
        "create_layer",
        &json!({"layer_id": "L1", "name": "Layer 1"}),
    );
    assert_eq!(created["ok"], json!(true), "建层应成功：{created}");
    let stroke = |x: i64| {
        json!({
            "tool": "brush_stroke",
            "arguments": {
                "brush": "100%_Opaque", "layer_id": "L1",
                "points": [[x, 100, 1], [x + 80, 140, 1], [x + 160, 100, 1]],
                "color": {"r": 255, "g": 0, "b": 0, "a": 255}, "size": 40
            }
        })
    };
    let batched = registry.call(
        &mut ctx,
        "batch",
        &json!({"calls": [stroke(20), stroke(20)]}),
    );
    assert_eq!(batched["ok"], json!(true), "纯笔触批次应全成：{batched}");
    assert_eq!(
        batched["stroke_calls"],
        json!(2),
        "两笔笔触子调用：{batched}"
    );
    let total_ms = batched["timings"]["total_ms"]
        .as_f64()
        .expect("batch 回执须带 timings.total_ms");
    let avg = batched["ms_per_stroke_avg"]
        .as_f64()
        .expect("batch 回执须带 ms_per_stroke_avg");
    assert!(
        (avg * 2.0 - total_ms).abs() <= 0.002 + 1e-9,
        "字段值须等于 total_ms/2（3 位小数舍入容差内）：avg={avg} total_ms={total_ms}"
    );
    let no_stroke = registry.call(
        &mut ctx,
        "batch",
        &json!({"calls": [
            {"tool": "create_layer", "arguments": {"layer_id": "L2", "name": "Layer 2"}},
            {"tool": "create_layer", "arguments": {"layer_id": "L3", "name": "Layer 3"}}
        ]}),
    );
    assert_eq!(
        no_stroke["ok"],
        json!(true),
        "非笔触批次应全成：{no_stroke}"
    );
    assert_eq!(
        no_stroke["stroke_calls"],
        json!(0),
        "无笔触子调用：{no_stroke}"
    );
    assert_eq!(
        no_stroke["ms_per_stroke_avg"],
        json!(0.0),
        "0 笔触时字段取 0.0（不可判）：{no_stroke}"
    );
}

struct ToggleFailBlobStore {
    inner: yanshi_core::blob::MemoryBlobStore,
    fail_put: std::sync::atomic::AtomicBool,
}

impl ToggleFailBlobStore {
    fn new() -> Self {
        Self {
            inner: yanshi_core::blob::MemoryBlobStore::new(),
            fail_put: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl yanshi_core::BlobStore for ToggleFailBlobStore {
    fn put(&self, bytes: &[u8]) -> yanshi_core::Result<yanshi_core::BlobHash> {
        if self.fail_put.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(yanshi_core::YanshiError::new(
                yanshi_core::ErrorCode::Degraded,
                yanshi_core::ErrorContext::detail("测试注入：Blob 存储 put 失败"),
            ));
        }
        self.inner.put(bytes)
    }
    fn put_cache(&self, bytes: &[u8]) -> yanshi_core::Result<yanshi_core::BlobHash> {
        self.inner.put_cache(bytes)
    }
    fn get(&self, hash: &yanshi_core::BlobHash) -> yanshi_core::Result<Vec<u8>> {
        self.inner.get(hash)
    }
    fn exists(&self, hash: &yanshi_core::BlobHash) -> bool {
        self.inner.exists(hash)
    }
    fn size(&self, hash: &yanshi_core::BlobHash) -> Option<u64> {
        self.inner.size(hash)
    }
    fn list(&self) -> yanshi_core::Result<Vec<yanshi_core::BlobEntry>> {
        self.inner.list()
    }
    fn remove(&self, hash: &yanshi_core::BlobHash) -> yanshi_core::Result<bool> {
        self.inner.remove(hash)
    }
}

#[test]
fn auto_bake_failure_is_sticky_and_manual_bake_clears_it() {
    let store = std::sync::Arc::new(ToggleFailBlobStore::new());
    let mut workspace =
        Workspace::with_store(store.clone(), crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_ab", 64, 64),
            "test:1",
            "s",
        )
        .unwrap();
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, "doc_ab", "test:1", "s");
    ctx.wait_for_render = false;
    let created = registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    assert_eq!(created["ok"], json!(true), "建层失败：{created}");
    let enabled = registry.call(
        &mut ctx,
        "update_layer",
        &json!({"layer_id": "L", "patch": {"auto_bake": true}}),
    );
    assert_eq!(enabled["ok"], json!(true), "开层开关失败：{enabled}");
    store
        .fail_put
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut soft_resp = Value::Null;
    let mut over_soft_resp = Value::Null;
    let mut trigger_resp = Value::Null;
    let mut retry_resp = Value::Null;
    for i in 1..=2049 {
        let resp = registry.call(
            &mut ctx,
            "draw_stroke",
            &json!({"layer_id": "L", "data": {"points": [[10, 10], [11, 10]], "size": 2, "color": [20, 20, 20, 255]}}),
        );
        assert_eq!(resp["ok"], json!(true), "第 {i} 笔失败：{resp}");
        match i {
            1432 => soft_resp = resp,
            1433 => over_soft_resp = resp,
            2047 => trigger_resp = resp,
            2048 => retry_resp = resp,
            _ => {}
        }
    }
    assert_eq!(
        soft_resp["auto_bake"]["status"],
        json!("soft_line"),
        "第 1432 笔应带软线节：{soft_resp}"
    );
    assert_eq!(
        soft_resp["auto_bake"]["warnings"][0]["code"],
        json!("AUTO_BAKE_SOFT_LINE"),
        "软线警告码不对：{soft_resp}"
    );
    assert!(
        over_soft_resp.get("auto_bake").is_none(),
        "第 1433 笔不应再带 auto_bake 节（软线已发过）：{over_soft_resp}"
    );
    assert_eq!(
        trigger_resp["auto_bake"]["status"],
        json!("failed"),
        "第 2047 笔应带 failed 节：{trigger_resp}"
    );
    assert_eq!(
        trigger_resp["auto_bake"]["warnings"][0]["code"],
        json!("AUTO_BAKE_FAILED"),
        "失败警告码不对：{trigger_resp}"
    );
    assert!(
        trigger_resp["auto_bake"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("测试注入"),
        "失败原因须来自注入的存储 put：{trigger_resp}"
    );
    assert!(
        retry_resp.get("auto_bake").is_none(),
        "第 2048 笔不应再尝试 bake（受阻态）：{retry_resp}"
    );
    let status = registry.call(&mut ctx, "get_bake_status", &json!({"layer_id": "L"}));
    assert_eq!(status["ok"], json!(true), "查状态失败：{status}");
    assert!(
        status["layers"][0]["blocked"].is_string(),
        "受阻态须可见：{status}"
    );
    assert_eq!(
        status["layers"][0]["unbaked"],
        json!(2050),
        "受阻后计数不重置：{status}"
    );
    store
        .fail_put
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let baked = registry.call(&mut ctx, "bake_layer", &json!({"layer_id": "L"}));
    assert_eq!(baked["ok"], json!(true), "手动 bake 失败：{baked}");
    assert_eq!(
        baked["status"],
        json!("applied"),
        "手动 bake 未应用：{baked}"
    );
    let status = registry.call(&mut ctx, "get_bake_status", &json!({"layer_id": "L"}));
    assert!(
        status["layers"][0]["blocked"].is_null(),
        "手动 bake 成功后受阻态须清除：{status}"
    );
    assert_eq!(
        status["layers"][0]["unbaked"],
        json!(0),
        "手动 bake 后未 bake 数须归零：{status}"
    );
    assert_eq!(
        status["layers"][0]["last_bake"]["origin"],
        json!("manual"),
        "手动 bake 的来源须读作 manual：{status}"
    );
}
use super::tools_geometry::resample_compiled;

#[test]
fn geometry_resample_identity_returns_same_grid() {
    let compiled = yanshi_render::selection::CompiledMask {
        bbox: [0, 0, 3, 2],
        default_outside: 0.0,
        grid: vec![10, 20, 30, 40, 50, 60],
    };
    let (bbox, grid) = resample_compiled(&compiled, 0, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 3, 2);
    assert_eq!(bbox, [0, 0, 3, 2]);
    assert_eq!(grid, vec![10, 20, 30, 40, 50, 60]);
}

#[test]
fn geometry_resample_flip_horizontal_is_an_exact_permutation() {
    let compiled = yanshi_render::selection::CompiledMask {
        bbox: [0, 0, 4, 2],
        default_outside: 0.0,
        grid: vec![10, 20, 30, 40, 50, 60, 70, 80],
    };
    let (bbox, grid) = resample_compiled(&compiled, 0, &[-1.0, 0.0, 0.0, 1.0, 4.0, 0.0], 4, 2);
    assert_eq!(bbox, [0, 0, 4, 2]);
    assert_eq!(grid, vec![40, 30, 20, 10, 80, 70, 60, 50]);
}

#[test]
fn geometry_resample_all_default_collapses_to_one_pixel() {
    let compiled = yanshi_render::selection::CompiledMask {
        bbox: [0, 0, 2, 2],
        default_outside: 0.0,
        grid: vec![0, 0, 0, 0],
    };
    let (bbox, grid) = resample_compiled(&compiled, 0, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 2, 2);
    assert_eq!(bbox, [0, 0, 1, 1]);
    assert_eq!(grid, vec![0]);
}

#[test]
fn pure_eraser_predicate_covers_the_trigger_and_its_exclusions() {
    use hokusai::{BrushInput, BrushSetting, InputMapping};
    let mut pure = hokusai::Brush::new();
    pure.get_mut(BrushSetting::Eraser).base_value = 1.0;
    assert!(
        super::brush_is_pure_eraser(&pure),
        "恒 1 无输入的橡皮必须是纯橡皮"
    );

    let mut partial = hokusai::Brush::new();
    partial.get_mut(BrushSetting::Eraser).base_value = 0.5;
    assert!(
        !super::brush_is_pure_eraser(&partial),
        "半擦是带色涂抹，不是纯擦除"
    );

    let mut modulated = hokusai::Brush::new();
    modulated.get_mut(BrushSetting::Eraser).base_value = 1.0;
    modulated
        .get_mut(BrushSetting::Eraser)
        .inputs
        .push(InputMapping::new(BrushInput::Pressure));
    assert!(
        !super::brush_is_pure_eraser(&modulated),
        "压感调制的橡皮（particules_eraser 类）不走擦除路"
    );

    let mut mixed = hokusai::Brush::new();
    mixed.get_mut(BrushSetting::Eraser).base_value = 1.0;
    mixed.get_mut(BrushSetting::Smudge).base_value = 1.0;
    assert!(
        !super::brush_is_pure_eraser(&mixed),
        "smudge 混橡皮（Eraser.myb 类）不走擦除路"
    );

    let mut colorized = hokusai::Brush::new();
    colorized.get_mut(BrushSetting::Eraser).base_value = 1.0;
    colorized.get_mut(BrushSetting::Colorize).base_value = 1.0;
    assert!(
        !super::brush_is_pure_eraser(&colorized),
        "colorize 混橡皮不走擦除路"
    );
}

#[test]
fn brush_params_catalog_matches_registry() {
    let entries = brush_params_catalog_entries();
    let registry: Vec<&str> = hokusai::BrushSetting::ALL
        .iter()
        .map(|setting| setting.cname())
        .collect();
    let catalog: Vec<&str> = entries.iter().map(|entry| entry.cname).collect();
    assert_eq!(
        catalog, registry,
        "描述表键集合必须 == BrushSetting::ALL（顺序也一致）"
    );
    assert!(
        entries
            .iter()
            .all(|entry| entry.gloss != BRUSH_PARAM_GLOSS_PENDING),
        "描述表里出现“语义待补”标记 ⇒ 注册表新增字段而语义表未同步"
    );
    let empty = hokusai::myb::from_str("{}").expect("空笔刷必须能解析");
    for entry in &entries {
        let setting = hokusai::BrushSetting::ALL
            .iter()
            .find(|setting| setting.cname() == entry.cname)
            .expect("描述表键必须在注册表里");
        assert_eq!(
            entry.default_base,
            empty.get(*setting).base_value,
            "键 {} 的缺省值必须 == 空笔刷实测值（不许手抄）",
            entry.cname
        );
    }
}

#[test]
fn brush_params_catalog_rendered_in_brush_stroke_schema() {
    let registry = ToolRegistry::full();
    let schema = registry
        .input_schema("brush_stroke")
        .expect("brush_stroke 必须有 input_schema");
    let description = schema["inputSchema"]["properties"]["brush_params"]["description"]
        .as_str()
        .expect("brush_params 必须有描述");
    for setting in hokusai::BrushSetting::ALL {
        assert!(
            description.contains(&format!("`{}`", setting.cname())),
            "brush_stroke 描述里缺键 {}",
            setting.cname()
        );
    }
    assert!(
        !description.contains(BRUSH_PARAM_GLOSS_PENDING),
        "渲染出的描述里不许出现“语义待补”标记"
    );
}

#[test]
fn tools_list_query_behaviour() {
    let registry = ToolRegistry::full();

    let plain = registry.tools_list_json();
    let empty = ToolsListQuery::from_json(&json!({})).expect("空对象必须能解析");
    assert!(empty.is_empty());
    let filtered = registry.tools_list_filtered(&empty);
    assert_eq!(
        serde_json::to_string(&filtered).expect("序列化"),
        serde_json::to_string(&plain).expect("序列化"),
        "空查询输出必须与今天逐字节相同（不加 total）"
    );
    assert!(filtered.get("total").is_none(), "空查询不许加 total 字段");

    let q = ToolsListQuery::from_json(&json!({"q": "BRUSH"})).expect("q 必须能解析");
    let result = registry.tools_list_filtered(&q);
    let tools = result["tools"].as_array().expect("tools 必须是数组");
    assert!(
        !tools.is_empty(),
        "q=BRUSH 必须命中工具（空结果即查询未生效）"
    );
    for tool in tools {
        let name = tool["name"].as_str().unwrap_or("");
        let full_summary = super::ALL_TOOLS
            .iter()
            .find(|spec| spec.name == name)
            .map(|spec| spec.summary)
            .unwrap_or("");
        let haystack = format!("{name} {full_summary}").to_lowercase();
        assert!(
            haystack.contains("brush"),
            "q 命中的工具名或完整描述必须含子串：{name}"
        );
    }
    assert_eq!(
        result["total"].as_u64().expect("有参数时必须有 total") as usize,
        tools.len(),
        "无分页时 total 必须 == 返回条数"
    );

    let profile_query =
        ToolsListQuery::from_json(&json!({"profile": "photo"})).expect("profile 必须能解析");
    let via_query = registry.tools_list_filtered(&profile_query);
    let via_registry = ToolRegistry::with_profiles(&[Profile::Photo]).tools_list_json();
    let names_of = |value: &Value| -> Vec<String> {
        value["tools"]
            .as_array()
            .expect("tools 必须是数组")
            .iter()
            .map(|tool| tool["name"].as_str().expect("工具必须有 name").to_owned())
            .collect()
    };
    assert_eq!(
        names_of(&via_query),
        names_of(&via_registry),
        "profile 查询的工具集合必须 == with_profiles 的集合"
    );

    let full_count = plain["tools"].as_array().expect("tools 必须是数组").len();
    let page_query = ToolsListQuery::from_json(&json!({"limit": 2})).expect("limit 必须能解析");
    let page = registry.tools_list_filtered(&page_query);
    assert_eq!(page["tools"].as_array().expect("tools 必须是数组").len(), 2);
    assert_eq!(
        page["total"].as_u64().expect("有参数时必须有 total") as usize,
        full_count,
        "total 是过滤后总数（切页前），不是页内条数"
    );
    let past_end =
        ToolsListQuery::from_json(&json!({"offset": 100000})).expect("offset 必须能解析");
    let past = registry.tools_list_filtered(&past_end);
    assert_eq!(
        past["tools"].as_array().expect("tools 必须是数组").len(),
        0,
        "offset 越界必须是空页"
    );
    assert_eq!(
        past["total"].as_u64().expect("有参数时必须有 total") as usize,
        full_count,
        "offset 越界时 total 照给"
    );

    assert!(
        ToolsListQuery::from_json(&json!({"q": 123})).is_err(),
        "q 非数字符串必须错"
    );
    assert!(
        ToolsListQuery::from_json(&json!({"profile": "NoSuch"})).is_err(),
        "未知 profile 名必须错"
    );
    assert!(
        ToolsListQuery::from_json(&json!({"limit": -1})).is_err(),
        "负数 limit 必须错"
    );
    assert!(
        ToolsListQuery::from_json(&json!({"limit": 1.5})).is_err(),
        "非整数 limit 必须错"
    );
    assert!(
        ToolsListQuery::from_json(&json!([])).is_err(),
        "非对象 params 必须错"
    );
    assert!(
        ToolsListQuery::from_json(&json!({"zzz": 1})).is_ok(),
        "未知字段必须忽略（不报错）"
    );
}

#[test]
fn memory_status_tool_is_core_readonly_and_dispatches() {
    let spec = super::ALL_TOOLS
        .iter()
        .find(|tool| tool.name == "memory_status")
        .expect("memory_status 必须注册");
    assert_eq!(spec.profile, super::Profile::Core, "必须进缺省面");
    assert!(!spec.mutating, "只读工具");
    assert!(spec.params.is_empty(), "无参数");
    let mut workspace = budget_fields_setup("mem_tool_doc");
    let registry = super::ToolRegistry::full();
    let mut ctx = super::ToolContext::new(&mut workspace, "mem_tool_doc", "test:1", "s");
    let response = registry.call(&mut ctx, "memory_status", &json!({}));
    assert_eq!(response["ok"], json!(true), "工具应成功：{response}");
    let status = &response["memory_status"];
    assert_eq!(status["warn_bytes"], json!(2_048u64 * 1_024 * 1_024));
    assert_eq!(status["hard_bytes"], json!(4_096u64 * 1_024 * 1_024));
    assert_eq!(status["level"], json!("ok"));
    assert_eq!(status["documents"].as_array().map(Vec::len), Some(1));
    assert!(
        status.get("process_rss_bytes").is_some(),
        "RSS 参照键必须存在（非 Linux 为 null）：{response}"
    );
}

#[test]
fn commit_response_carries_memory_status_only_when_sampled() {
    let mut workspace = budget_fields_setup("mem_resp_doc");
    let mut result = workspace
        .commit(
            "mem_resp_doc",
            yanshi_core::Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "test:1",
                "s",
                json!({"layer_id": "layer_1"}),
            ),
            "test:1",
            false,
        )
        .expect("提交应成功");
    assert!(
        result.memory_status.is_none(),
        "首笔非采样点，回执采样字段应为空"
    );
    let plain = super::commit_response(&result, None, None, Vec::new());
    assert!(
        plain.get("memory_status").is_none(),
        "非采样提交的响应不许多出 memory_status 键：{plain}"
    );
    result.memory_status = Some(workspace.session_memory_status());
    let sampled = super::commit_response(&result, None, None, Vec::new());
    assert_eq!(sampled["memory_status"]["level"], json!("ok"));
    assert!(
        sampled["memory_status"]["total_bytes"].is_number(),
        "采样响应须带总量：{sampled}"
    );
}

#[test]
fn short_summaries_cover_every_registered_tool() {
    assert_eq!(
        super::TOOL_SHORT_SUMMARIES.len(),
        super::ALL_TOOLS.len(),
        "摘要表长必须 == 注册工具数（空表/缺项/多余项都会红）"
    );
    for tool in super::ALL_TOOLS {
        let hits: Vec<&&str> = super::TOOL_SHORT_SUMMARIES
            .iter()
            .filter(|(name, _)| *name == tool.name)
            .map(|(_, summary)| summary)
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "{} 在摘要表里必须恰有一条（实测 {} 条）",
            tool.name,
            hits.len()
        );
        let summary = hits[0];
        assert!(!summary.is_empty(), "{} 的摘要不能为空", tool.name);
        assert!(!summary.contains('\n'), "{} 的摘要必须是单行", tool.name);
        assert!(
            summary.chars().count() <= 120,
            "{} 的摘要超 120 字（实测 {} 字）：{summary}",
            tool.name,
            summary.chars().count()
        );
        assert!(
            summary.chars().count() <= tool.summary.chars().count(),
            "{} 的摘要比完整描述还长（摘要 {} 字，完整 {} 字）：{summary}",
            tool.name,
            summary.chars().count(),
            tool.summary.chars().count()
        );
        for marker in ["**", "★", "✓", "✗"] {
            assert!(
                !summary.contains(marker),
                "{} 的摘要不许带 {} 标记：{summary}",
                tool.name,
                marker
            );
        }
    }
    for (name, _) in super::TOOL_SHORT_SUMMARIES {
        assert!(
            super::ALL_TOOLS.iter().any(|tool| tool.name == *name),
            "摘要表里有孤儿条目（注册表里没有）：{name}"
        );
    }
}

#[test]
fn slim_list_entries_are_smaller_than_full_contracts() {
    fn max_description_len(value: &Value) -> usize {
        match value {
            Value::Object(map) => {
                let own = match map.get("description") {
                    Some(Value::String(text)) => text.chars().count(),
                    _ => 0,
                };
                map.values().map(max_description_len).fold(own, usize::max)
            }
            Value::Array(items) => items.iter().map(max_description_len).fold(0, usize::max),
            _ => 0,
        }
    }
    let registry = ToolRegistry::full();
    let list = registry.tools_list_json();
    let entries = list["tools"].as_array().expect("tools 必须是数组");
    assert!(!entries.is_empty(), "精简清单不能为空");
    for entry in entries {
        let name = entry["name"].as_str().expect("条目必须有 name");
        assert!(
            entry.get("example").is_none(),
            "{name} 的精简条目不许带 example"
        );
        assert!(
            entry["inputSchema"].get("description").is_none(),
            "{name} 的精简 inputSchema 不许带顶层 description（条目级 description 已是摘要）"
        );
        assert!(
            max_description_len(entry) <= 240,
            "{name} 的精简条目里还有超 240 字的 description"
        );
        assert!(
            !entry["description"].as_str().unwrap_or("").contains('\n'),
            "{name} 的精简 description 必须是单行"
        );
        let full = super::tool_full_value(name).expect("清单里的工具必须有完整契约");
        assert!(
            serde_json::to_string(entry).expect("序列化").len()
                < serde_json::to_string(&full).expect("序列化").len(),
            "{name} 的精简条目必须严格短于完整契约"
        );
        assert_eq!(
            full["description"].as_str().unwrap_or(""),
            super::ALL_TOOLS
                .iter()
                .find(|tool| tool.name == name)
                .expect("注册表里有")
                .summary,
            "{name} 的完整契约 description 必须是完整 summary"
        );
    }
    let full_brush = super::tool_full_value("brush_stroke").expect("brush_stroke 有完整契约");
    assert!(
        full_brush["inputSchema"]["properties"]["brush_params"]["description"].is_string(),
        "完整契约里 brush_stroke.brush_params 必须有描述"
    );
    let slim_brush = entries
        .iter()
        .find(|entry| entry["name"] == "brush_stroke")
        .expect("清单里有 brush_stroke");
    let slim_desc = slim_brush["inputSchema"]["properties"]["brush_params"]
        .get("description")
        .and_then(|description| description.as_str())
        .expect("精简条目里 brush_stroke.brush_params 必须还留着描述（截短不断链）");
    let full_desc = full_brush["inputSchema"]["properties"]["brush_params"]["description"]
        .as_str()
        .expect("完整契约里有描述");
    assert!(
        slim_desc.chars().count() <= 240 && slim_desc.len() < full_desc.len(),
        "精简条目里 brush_stroke.brush_params 的长描述必须被截短（否则裁剪是摆设）"
    );
    assert!(slim_desc.ends_with('…'), "截短的描述必须带 `…` 尾标");
}

#[test]
fn yanshi_help_names_topic_and_errors() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("help_doc", 32, 32),
            "test:1",
            "s",
        )
        .expect("建文档");
    let mut ctx = ToolContext::new(&mut workspace, "help_doc", "test:1", "s");
    let registry = ToolRegistry::full();
    let call = |ctx: &mut ToolContext<'_>, args: &Value| registry.call(ctx, "yanshi_help", args);

    let one = call(&mut ctx, &json!({"names": ["brush_stroke"]}));
    assert_eq!(one["ok"], json!(true), "names 应成功：{one}");
    assert_eq!(one["tools"][0]["name"], json!("brush_stroke"));
    assert!(
        one["tools"][0]["description"]
            .as_str()
            .unwrap_or("")
            .contains("MyPaint"),
        "完整契约的 description 必须是完整 summary：{one}"
    );
    assert!(
        one["tools"][0]["inputSchema"]["properties"]["brush_params"]["description"].is_string(),
        "完整契约必须带 brush_params 的长描述：{one}"
    );
    assert!(
        one["tools"][0].get("example").is_some(),
        "完整契约必须带 example：{one}"
    );
    let two = call(
        &mut ctx,
        &json!({"names": ["brush_stroke", "get_document"]}),
    );
    assert_eq!(two["tools"].as_array().expect("tools 是数组").len(), 2);

    let slim = call(&mut ctx, &json!({"names": ["brush_stroke"], "full": false}));
    assert_eq!(slim["ok"], json!(true), "full:false 应成功：{slim}");
    assert!(
        slim["tools"][0].get("example").is_none(),
        "full:false 不许带 example：{slim}"
    );
    assert!(
        slim["tools"][0]["description"]
            .as_str()
            .unwrap_or("")
            .chars()
            .count()
            <= 120,
        "full:false 的 description 必须是一句话摘要：{slim}"
    );

    let empty = call(&mut ctx, &json!({"names": []}));
    assert_eq!(empty["ok"], json!(false), "names 为空必须错：{empty}");
    assert!(
        empty["context"]["detail"]
            .as_str()
            .unwrap_or("")
            .contains("1–3"),
        "空 names 的报错要说清 1–3 上限：{empty}"
    );
    let four = call(&mut ctx, &json!({"names": ["a", "b", "c", "d"]}));
    assert_eq!(four["ok"], json!(false), "names 超 3 个必须错：{four}");
    let unknown = call(&mut ctx, &json!({"names": ["frobnicate_canvas"]}));
    assert_eq!(unknown["ok"], json!(false), "未知工具名必须错：{unknown}");
    assert!(
        unknown["context"]["detail"]
            .as_str()
            .unwrap_or("")
            .contains("最接近的候选"),
        "未知工具名的报错要列候选：{unknown}"
    );

    let topic = call(&mut ctx, &json!({"topic": "core"}));
    assert_eq!(topic["ok"], json!(true), "topic=core 应成功：{topic}");
    assert_eq!(topic["topic"], json!("core"));
    assert!(
        topic["guide"].as_str().unwrap_or("").contains("core"),
        "指引要提到该组：{topic}"
    );
    assert!(
        !topic["tools"].as_array().expect("tools 是数组").is_empty(),
        "core 组指引不能为空"
    );
    let bad_topic = call(&mut ctx, &json!({"topic": "nope"}));
    assert_eq!(
        bad_topic["ok"],
        json!(false),
        "未知 topic 必须错：{bad_topic}"
    );

    let both = call(
        &mut ctx,
        &json!({"names": ["brush_stroke"], "topic": "core"}),
    );
    assert_eq!(both["ok"], json!(false), "names+topic 同给必须错：{both}");
    let neither = call(&mut ctx, &json!({}));
    assert_eq!(neither["ok"], json!(false), "都不给必须错：{neither}");
    let topic_full = call(&mut ctx, &json!({"topic": "core", "full": true}));
    assert_eq!(
        topic_full["ok"],
        json!(false),
        "topic+full 必须错：{topic_full}"
    );
}

#[test]
fn topic_help_covers_all_nine_topics() {
    let names_of = |value: &Value| {
        value["tools"]
            .as_array()
            .expect("tools 是数组")
            .iter()
            .map(|tool| tool["name"].as_str().expect("有 name").to_owned())
            .collect::<Vec<_>>()
    };
    for topic in [
        "core",
        "history",
        "changeset",
        "retouch",
        "conflict",
        "annotation",
        "collab",
        "structure",
        "photo",
    ] {
        let help = super::topic_help(topic).expect("9 个 topic 都应有指引");
        assert_eq!(help["topic"], json!(topic));
        assert!(
            !help["tools"].as_array().expect("tools 是数组").is_empty(),
            "{topic} 组的指引不能为空"
        );
        for tool in help["tools"].as_array().unwrap() {
            assert!(
                super::ALL_TOOLS
                    .iter()
                    .any(|spec| spec.name == tool["name"].as_str().unwrap_or("")),
                "{topic} 指引里有注册表外的工具：{}",
                tool["name"]
            );
        }
    }
    assert!(super::topic_help("nope").is_err(), "未知 topic 必须错");
    let photo: std::collections::BTreeSet<String> =
        names_of(&super::topic_help("photo").expect("photo 指引"))
            .into_iter()
            .collect();
    let expected: std::collections::BTreeSet<String> = super::PHOTO_TOOLS
        .iter()
        .map(|name| name.to_string())
        .collect();
    assert_eq!(photo, expected, "photo 组必须 == PHOTO_TOOLS 白名单");
    let core: std::collections::BTreeSet<String> =
        names_of(&super::topic_help("core").expect("core 指引"))
            .into_iter()
            .collect();
    let expected_core: std::collections::BTreeSet<String> = super::ALL_TOOLS
        .iter()
        .filter(|tool| tool.profile == Profile::Core)
        .map(|tool| tool.name.to_owned())
        .collect();
    assert_eq!(
        core, expected_core,
        "core 组必须 == profile 为 Core 的注册工具"
    );
}

#[test]
fn trim_long_descriptions_truncates_long_prose() {
    let mut value = json!({
        "description": "x".repeat(241),
        "type": "object",
        "properties": {
            "short": {"type": "string", "description": "y".repeat(240)},
            "long": {"type": "string", "description": "z".repeat(241)},
        },
        "required": ["short"],
    });
    super::trim_long_descriptions(&mut value);
    let expected_top = format!("{}…", "x".repeat(239));
    assert_eq!(
        value["description"].as_str().unwrap(),
        expected_top.as_str(),
        "241 字的顶层 description 必须截短到 240 字（带 `…`）"
    );
    assert_eq!(value["type"], json!("object"), "type 不许动");
    assert_eq!(value["required"], json!(["short"]), "required 不许动");
    assert_eq!(
        value["properties"]["short"]["description"]
            .as_str()
            .unwrap(),
        "y".repeat(240),
        "240 字的描述必须原样保留（边界是 >240 才裁）"
    );
    let expected_nested = format!("{}…", "z".repeat(239));
    assert_eq!(
        value["properties"]["long"]["description"].as_str().unwrap(),
        expected_nested.as_str(),
        "241 字的嵌套描述必须截短到 240 字（带 `…`）"
    );
}

#[test]
fn brush_stroke_spectral_engine_params_whitelist_and_timelapse_meta() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_spec", 128, 128),
            "test:1",
            "s",
        )
        .unwrap();
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, "doc_spec", "test:1", "s");
    let layer = registry.call(&mut ctx, "create_layer", &json!({"name": "ink"}));
    assert_eq!(layer["ok"], json!(true));
    let layer_id = layer["layer_id"].as_str().unwrap().to_string();

    let res = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "brush": "maobi-jianhao",
            "size": 18.0,
            "paper_type": "xuan_raw",
            "spectral_engine": true,
            "canvas_width_mm": 320.0,
            "sim_mode": "interactive_exact",
            "three_tone_dip": {
                "water": 0.72,
                "base": ["pine_soot", 0.35],
                "waist": ["indigo", 0.55, 0.2],
                "tip": ["pine_soot", 0.95]
            },
            "points": [
                {"x": 20.0, "y": 64.0, "pressure": 0.65},
                {"x": 64.0, "y": 64.0, "pressure": 0.85},
                {"x": 108.0, "y": 64.0, "pressure": 0.55}
            ]
        }),
    );
    assert_eq!(
        res["ok"],
        json!(true),
        "MCP brush_stroke must accept spectral_engine/canvas_width_mm/sim_mode/three_tone_dip: {res}"
    );

    let doc = workspace.document("doc_spec").unwrap();
    let last_atom = doc
        .log_since(0)
        .into_iter()
        .last()
        .expect("stroke atom must be recorded");
    let meta = last_atom
        .payload
        .get("source")
        .and_then(|s| s.get("v4_physics_stroke"))
        .expect("v4_physics_stroke metadata must be persisted for timelapse");
    assert_eq!(meta.get("spectral_engine"), Some(&json!(true)));
    assert_eq!(meta.get("canvas_width_mm"), Some(&json!(320.0)));
    assert_eq!(meta.get("sim_mode"), Some(&json!("interactive_exact")));
    assert!(meta.get("three_tone_dip").is_some());
}

#[test]
fn plan_xieyi_leash_idioms_execute_cleanly_through_mcp_brush_stroke() {
    let mut workspace = Workspace::in_memory(crate::document::DocumentSettings::default());
    workspace
        .create_document(
            crate::document::NewDocument::new("doc_leash", 512, 512),
            "test:1",
            "s",
        )
        .unwrap();
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, "doc_leash", "test:1", "s");
    let layer = registry.call(
        &mut ctx,
        "create_layer",
        &json!({ "name": "ink", "paper_type": "xuan_raw" }),
    );
    assert_eq!(layer["ok"], json!(true));
    let layer_id = layer["layer_id"].as_str().unwrap().to_string();

    // 1. 校验 plan_rock_cun 支持 pima / 披麻 路由
    let pima_via_cun = registry.call(
        &mut ctx,
        "plan_rock_cun",
        &json!({ "style": "pima", "layer_id": layer_id, "bbox": [60, 60, 360, 260] }),
    );
    assert_eq!(pima_via_cun["ok"], json!(true));
    assert_eq!(pima_via_cun["subject"], json!("pima_cun"));

    // 2. 校验全部 5 个 leash 写意题材的输出参数可直接原样通过 MCP 严格参数校验并执行 brush_stroke（无需剔除 leash_cfg）
    for subj in [
        "mountain_zigzag_wash",
        "pima_cun",
        "moss_dots",
        "bamboo_leaf",
        "plum_blossom",
    ] {
        let plan = registry.call(
            &mut ctx,
            "plan_xieyi_strokes",
            &json!({
                "subject": subj,
                "layer_id": layer_id,
                "bbox": [80, 80, 340, 300],
                "seed": 2026
            }),
        );
        assert_eq!(
            plan["ok"],
            json!(true),
            "plan_xieyi_strokes failed for {subj}: {plan}"
        );
        let stroke0 = &plan["strokes"][0]["brush_stroke_args"];
        assert!(
            stroke0.get("leash_cfg").is_some(),
            "{subj} must emit leash_cfg"
        );

        let res = registry.call(&mut ctx, "brush_stroke", stroke0);
        assert_eq!(
            res["ok"],
            json!(true),
            "MCP brush_stroke must accept {subj} brush_stroke_args verbatim (with leash_cfg): {res}"
        );
        assert_eq!(
            res["landed"],
            json!(true),
            "{subj} stroke must land pixels: {res}"
        );
    }

    // 3. 校验原子日志持久化了 leash_cfg 以便延时摄影无损回放
    let doc = workspace.document("doc_leash").unwrap();
    let last_atom = doc.log_since(0).into_iter().last().expect("atom recorded");
    let meta = last_atom
        .payload
        .get("source")
        .and_then(|s| s.get("v4_physics_stroke"))
        .expect("v4_physics_stroke metadata present");
    assert!(
        meta.get("leash_cfg").is_some(),
        "leash_cfg must be persisted for timelapse replay"
    );
}
