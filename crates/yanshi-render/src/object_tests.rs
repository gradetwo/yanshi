use super::*;
use serde_json::json;
use yanshi_core::{Object, ObjectType, Transform};

#[test]
fn baked_base_parse_and_affine_compose() {
    let mut data = json!({"baked_base": true, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "width": 4, "height": 3, "source_up_to_seq": 9});
    let _ = &mut data;
    let object = Object {
        seq: 10,
        id: "baked:L1".to_owned(),
        layer_id: "L1".to_owned(),
        object_type: ObjectType::RasterPatch,
        z_index: 0,
        visible: true,
        enabled: true,
        locked: false,
        metadata: serde_json::Value::Null,
        transform: Transform::IDENTITY,
        style: None,
        versions: vec![],
        current_version: None,
        created_by: "a".to_owned(),
        deleted_by: None,
        data,
        blobs: vec![],
    };
    let prim = parse_object(&object);
    assert!(matches!(
        prim,
        Primitive::BakedBase {
            width: 4,
            height: 3,
            ..
        }
    ));
    let scaled = transform_primitive(
        prim,
        &Transform {
            matrix: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            pivot: [0.0, 0.0],
        },
    );
    if let Primitive::BakedBase { transform, .. } = scaled {
        assert_eq!(transform.apply_point(4.0, 3.0), (8.0, 6.0));
    } else {
        panic!("应为 BakedBase");
    }
}

#[test]
fn baked_base_parse_uses_bake_atom_seq_not_waterlevel() {
    let mk = |data: Value| {
        let object = Object {
            seq: 1,
            id: "baked:L1".to_owned(),
            layer_id: "L1".to_owned(),
            object_type: ObjectType::RasterPatch,
            z_index: 0,
            visible: true,
            enabled: true,
            locked: false,
            metadata: Value::Null,
            transform: Transform::IDENTITY,
            style: None,
            versions: vec![],
            current_version: None,
            created_by: "a".to_owned(),
            deleted_by: None,
            data,
            blobs: vec![],
        };
        parse_object(&object)
    };
    let new = mk(
        json!({"baked_base": true, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "width": 4, "height": 3, "bake_seq": 7, "source_up_to_seq": 6}),
    );
    assert!(matches!(
        new,
        Primitive::BakedBase {
            bake_seq: 7,
            source_up_to_seq: 6,
            ..
        }
    ));
    let legacy = mk(
        json!({"baked_base": true, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "width": 4, "height": 3, "source_up_to_seq": 6}),
    );
    assert!(matches!(
        legacy,
        Primitive::BakedBase {
            bake_seq: 6,
            source_up_to_seq: 6,
            ..
        }
    ));
}

#[test]
fn affine_sample_identity_is_exact_and_outside_is_transparent() {
    let src: Vec<u8> = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let out = sample_affine_rgba8(
        &src,
        2,
        2,
        yanshi_core::bake::Affine2D::IDENTITY,
        AffineSampleDest {
            origin: (0, 0),
            width: 4,
            height: 4,
            step: 1,
        },
    )
    .expect("小尺寸采样缓冲分配不应失败");
    assert_eq!(&out[0..4], &[255, 0, 0, 255]);
    assert_eq!(&out[4..8], &[0, 255, 0, 255]);
    assert_eq!(&out[8..12], &[0, 0, 0, 0]);
    assert_eq!(&out[16..20], &[0, 0, 255, 255]);
    assert_eq!(&out[20..24], &[255, 255, 255, 255]);
    assert_eq!(&out[24..28], &[0, 0, 0, 0]);
    assert_eq!(&out[60..64], &[0, 0, 0, 0]);
}

/// 翻转后 RasterPatch 的包围盒必须按变换后四个角的外接矩形算，
#[test]
fn raster_patch_flip_bbox_uses_transformed_corners() {
    let mut patch = object(
        ObjectType::RasterPatch,
        json!({
            "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
            "width": 64,
            "height": 24,
            "region": {"x": 18, "y": 48, "w": 64, "h": 24},
        }),
    );
    patch.transform = Transform {
        matrix: [-1.0, 0.0, 0.0, 1.0, 200.0, 0.0],
        pivot: [0.0, 0.0],
    };
    assert_eq!(
        object_bbox(&patch).unwrap(),
        Bbox::new(118.0, 48.0, 64.0, 24.0),
        "翻转后补丁范围应为原范围的镜像 [118,48,182,72]"
    );
}

/// 纯平移仍走旧口径：折进原点、transform 保持 IDENTITY
#[test]
fn raster_patch_translation_still_folds_into_offset() {
    let mut patch = object(
        ObjectType::RasterPatch,
        json!({
            "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
            "width": 64,
            "height": 24,
            "region": {"x": 18, "y": 48, "w": 64, "h": 24},
        }),
    );
    patch.transform = Transform {
        matrix: [1.0, 0.0, 0.0, 1.0, 10.0, 5.0],
        pivot: [0.0, 0.0],
    };
    assert_eq!(
        object_bbox(&patch).unwrap(),
        Bbox::new(28.0, 53.0, 64.0, 24.0)
    );
    if let Primitive::RasterPatch { offset, .. } =
        transform_primitive(parse_object(&patch), &patch.transform)
    {
        assert_eq!(offset, (28.0, 53.0));
    } else {
        panic!("应为 RasterPatch");
    }
}

/// 线性采样与字节采样在整数翻转下逐通道一致（源 RGB 取 0/1 极值，
#[test]
fn affine_sample_linear_flip_matches_rgba8() {
    let rgb: Vec<f32> = vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    let rgba8: Vec<u8> = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let flip = yanshi_core::bake::Affine2D([-1.0, 0.0, 0.0, 1.0, 2.0, 0.0]);
    let dest = AffineSampleDest {
        origin: (0, 0),
        width: 2,
        height: 2,
        step: 1,
    };
    let lin = sample_affine_linear(&rgb, 2, 2, flip, dest);
    let byt = sample_affine_rgba8(&rgba8, 2, 2, flip, dest).expect("小尺寸采样缓冲分配不应失败");
    assert_eq!(&lin[0..6], &[0.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(&lin[6..12], &[1.0, 1.0, 1.0, 0.0, 0.0, 1.0]);
    for (i, v) in lin.iter().enumerate() {
        let b = byt[(i / 3) * 4 + (i % 3)] as f32 / 255.0;
        assert!((v - b).abs() < 1e-6, "通道 {i} 线性 {v} 与字节 {b} 不一致");
    }
}

fn object(object_type: ObjectType, data: Value) -> Object {
    Object {
        seq: 0,
        id: "obj_1".to_owned(),
        layer_id: "layer_1".to_owned(),
        object_type,
        z_index: 0,
        visible: true,
        enabled: true,
        locked: false,
        metadata: Value::Null,
        transform: Transform::IDENTITY,
        style: None,
        versions: vec!["a1".to_owned()],
        current_version: Some("a1".to_owned()),
        created_by: "a1".to_owned(),
        deleted_by: None,
        data,
        blobs: Vec::new(),
    }
}

#[test]
fn shape_texture_parses_bitmap_source_and_leaves_pure_fill_alone() {
    let plain = object(
        ObjectType::Shape,
        json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 10.0, "h": 10.0}}}),
    );
    match parse_object(&plain) {
        Primitive::Shape { texture, .. } => assert!(texture.is_none()),
        other => panic!("期望 Shape，得到 {other:?}"),
    }
    let hash = format!("sha256:{}", "b".repeat(64));
    let textured = object(
        ObjectType::Shape,
        json!({
            "geometry": {"kind": "rect", "bbox": {"x": 10, "y": 10, "w": 10.0, "h": 10.0}},
            "texture": {
                "type": "bitmap",
                "blob_hash": hash,
                "source": {"x": 100, "y": 100, "w": 10.0, "h": 10.0},
                "width": 20,
                "height": 20
            }
        }),
    );
    match parse_object(&textured) {
        Primitive::Shape { texture, .. } => {
            let texture = texture.expect("给了 texture ⇒ 必须解析出来（不许静默丢 ✗）");
            assert_eq!(texture.source, Bbox::new(100.0, 100.0, 10.0, 10.0));
            assert_eq!((texture.width, texture.height), (20, 20));
            assert_eq!(texture.mime_type, "image/x-yanshi-raw");
            assert_eq!(texture.blob, hash.parse::<BlobHash>().unwrap());
        }
        other => panic!("期望 Shape，得到 {other:?}"),
    }
}

#[test]
fn shape_texture_region_source_is_unsupported_not_silently_dropped() {
    let value = object(
        ObjectType::Shape,
        json!({
            "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 10.0, "h": 10.0}},
            "texture": {
                "type": "region",
                "source": {"x": 100, "y": 100, "w": 10.0, "h": 10.0},
                "width": 10,
                "height": 10
            }
        }),
    );
    match parse_object(&value) {
        Primitive::Unsupported { reason } => {
            assert!(reason.contains("region"), "理由要说清是 region：{reason}");
        }
        other => panic!("region 必须 Unsupported，得到 {other:?}"),
    }
}

#[test]
fn stroke_primitive_parses_geometry_and_brush() {
    let object = object(
        ObjectType::Stroke,
        json!({"points": [[0.0, 0.0], [10.0, 0.0]], "size": 4.0, "color": [1.0, 0.0, 0.0, 1.0]}),
    );
    match parse_object(&object) {
        Primitive::Stroke { geometry, brush } => {
            assert_eq!(geometry.points.len(), 2);
            assert_eq!(brush.size, 4.0);
            assert_eq!(brush.color, [1.0, 0.0, 0.0, 1.0]);
        }
        other => panic!("期望 Stroke，得到 {other:?}"),
    }
    let bbox = object_bbox(&object).unwrap();
    assert_eq!(bbox, Bbox::new(-2.0, -2.0, 14.0, 4.0));
}

/// 反馈 3 期 A：`bbox_of_primitive`（渲染循环裁剪用）必须与旧 `object_bbox`
#[test]
fn bbox_of_primitive_matches_object_bbox() {
    let cases = vec![
        object(
            ObjectType::Stroke,
            json!({"points": [[0.0, 0.0], [10.0, 0.0]], "size": 4.0, "color": [1.0, 0.0, 0.0, 1.0]}),
        ),
        object(
            ObjectType::Shape,
            json!({"geometry": {"kind": "rect", "bbox": {"x": 3, "y": 4, "w": 10.0, "h": 6.0}}}),
        ),
        object(
            ObjectType::RasterPatch,
            json!({
                "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "mime_type": "image/x-yanshi-raw"},
                "width": 7,
                "height": 5,
                "region": {"x": 11, "y": 13, "w": 7, "h": 5},
            }),
        ),
        object(
            ObjectType::Text,
            json!({"text": "hi", "size": 10.0, "position": [2.0, 3.0]}),
        ),
    ];
    for mut obj in cases {
        for transform in [
            Transform::IDENTITY,
            Transform {
                matrix: [1.0, 0.0, 0.0, 1.0, 100.0, -50.0],
                pivot: [0.0, 0.0],
            },
        ] {
            obj.transform = transform;
            let via_primitive =
                bbox_of_primitive(&transform_primitive(parse_object(&obj), &obj.transform));
            assert_eq!(via_primitive, object_bbox(&obj));
        }
    }
    let bad = object(
        ObjectType::RasterPatch,
        json!({"bitmap": {"blob_hash": "bad"}}),
    );
    assert_eq!(
        bbox_of_primitive(&transform_primitive(parse_object(&bad), &bad.transform)),
        object_bbox(&bad)
    );
    assert!(object_bbox(&bad).is_none());
}

#[test]
fn shape_primitive_parses_rect_ellipse_polygon() {
    let rect = object(
        ObjectType::Shape,
        json!({"geometry": {"kind": "rect", "bbox": {"x": 1, "y": 2, "w": 3, "h": 4}}, "color": [0.0, 1.0, 0.0, 1.0]}),
    );
    match parse_object(&rect) {
        Primitive::Shape { kind, bbox, .. } => {
            assert_eq!(kind, ShapeKind::Rect);
            assert_eq!(bbox, Bbox::new(1.0, 2.0, 3.0, 4.0));
        }
        other => panic!("期望 Shape，得到 {other:?}"),
    }
    let polygon = object(
        ObjectType::Shape,
        json!({"geometry": {"kind": "polygon", "points": [[0, 0], [4, 0], [4, 4]]}}),
    );
    assert_eq!(
        object_bbox(&polygon).unwrap(),
        Bbox::new(0.0, 0.0, 4.0, 4.0)
    );
    let ellipse = object(
        ObjectType::Shape,
        json!({"geometry": {"kind": "ellipse", "bbox": {"x": 0, "y": 0, "w": 2, "h": 2}}}),
    );
    matches!(parse_object(&ellipse), Primitive::Shape { .. });
}

#[test]
fn shape_primitive_parses_path_with_control_point_bbox() {
    let path = object(
        ObjectType::Shape,
        json!({
            "geometry": {
                "kind": "path",
                "subpaths": [{
                    "start": [0, 0],
                    "closed": true,
                    "segments": [
                        {"op": "L", "to": [10, 0]},
                        {"op": "C", "c1": [30, 40], "c2": [-5, 20], "to": [0, 0]}
                    ]
                }]
            },
            "color": [1.0, 0.0, 0.0, 1.0]
        }),
    );
    match parse_object(&path) {
        Primitive::Shape {
            kind,
            bbox,
            points,
            subpaths,
            fill_rule,
            has_fill,
            ..
        } => {
            assert_eq!(kind, ShapeKind::Path);
            assert!(points.is_empty(), "Path 的 points 恒空（几何只存控制点）");
            assert_eq!(subpaths.len(), 1);
            assert!(subpaths[0].closed);
            assert_eq!(subpaths[0].segments.len(), 2);
            assert_eq!(fill_rule, FillRule::EvenOdd, "fill_rule 缺省 evenodd");
            assert!(has_fill, "给了 color ⇒ 有填充");
            assert_eq!(bbox, Bbox::new(-5.0, 0.0, 35.0, 40.0));
        }
        other => panic!("期望 Path Shape，得到 {other:?}"),
    }
    assert_eq!(
        object_bbox(&path).unwrap(),
        Bbox::new(-5.0, 0.0, 35.0, 40.0)
    );
    let stroke_only = object(
        ObjectType::Shape,
        json!({
            "geometry": {
                "kind": "path",
                "fill_rule": "nonzero",
                "subpaths": [{
                    "start": [0, 0],
                    "segments": [{"op": "L", "to": [10, 0]}]
                }]
            },
            "stroke_width": 2.0
        }),
    );
    match parse_object(&stroke_only) {
        Primitive::Shape {
            kind,
            fill_rule,
            has_fill,
            ..
        } => {
            assert_eq!(kind, ShapeKind::Path);
            assert_eq!(fill_rule, FillRule::NonZero);
            assert!(!has_fill, "没给 color ⇒ 无填充");
        }
        other => panic!("期望 Path Shape，得到 {other:?}"),
    }
}

#[test]
fn shape_path_illegal_payloads_are_unsupported_with_field_paths() {
    let cases: Vec<(Value, &str)> = vec![
        (
            json!({"geometry": {"kind": "path", "subpaths": [{"start": [0, 0], "segments": [{"op": "C", "c2": [1, 1], "to": [2, 2]}]}]}}),
            "subpaths[0].segments[0].c1",
        ),
        (
            json!({"geometry": {"kind": "path", "subpaths": [{"start": [0, 0], "segments": [{"op": "Q", "to": [2, 2]}]}]}}),
            "subpaths[0].segments[0].op",
        ),
        (
            json!({"geometry": {"kind": "path", "subpaths": []}}),
            "subpaths",
        ),
        (
            json!({"geometry": {"kind": "path", "subpaths": [{"start": [0, 0], "segments": []}]}}),
            "subpaths[0].segments",
        ),
        (
            json!({"geometry": {"kind": "path", "fill_rule": "winding", "subpaths": [{"start": [0, 0], "segments": [{"op": "L", "to": [1, 1]}]}]}}),
            "fill_rule",
        ),
        (
            json!({"geometry": {"kind": "path", "subpaths": [{"start": [0], "segments": [{"op": "L", "to": [1, 1]}]}]}}),
            "subpaths[0].start",
        ),
    ];
    for (data, needle) in cases {
        let obj = object(ObjectType::Shape, data);
        match parse_object(&obj) {
            Primitive::Unsupported { reason } => {
                assert!(
                    reason.contains(needle),
                    "错误应包含字段路径 {needle}，实测：{reason}"
                );
            }
            other => panic!("非法 path 应落 Unsupported，得到 {other:?}"),
        }
    }
}

#[test]
fn raster_patch_requires_size_and_hash() {
    let good = object(
        ObjectType::RasterPatch,
        json!({
            "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
            "width": 2,
            "height": 2,
            "region": {"x": 5, "y": 6, "w": 2, "h": 2},
        }),
    );
    match parse_object(&good) {
        Primitive::RasterPatch {
            width,
            height,
            offset,
            mime_type,
            ..
        } => {
            assert_eq!((width, height), (2, 2));
            assert_eq!(offset, (5.0, 6.0));
            assert_eq!(mime_type, "image/x-yanshi-raw");
        }
        other => panic!("期望 RasterPatch，得到 {other:?}"),
    }
    assert_eq!(object_bbox(&good).unwrap(), Bbox::new(5.0, 6.0, 2.0, 2.0));

    let missing = object(
        ObjectType::RasterPatch,
        json!({"bitmap": {"blob_hash": "bad"}}),
    );
    assert!(matches!(
        parse_object(&missing),
        Primitive::Unsupported { .. }
    ));
    assert!(object_bbox(&missing).is_none());
}

/// 文本**已经实现**（路线 A 最小切片：内置 5×7 ASCII 位图字体 ✓），
#[test]
fn text_parses_into_the_text_primitive() {
    let parsed = parse_object(&object(
        ObjectType::Text,
        json!({"text": "AB", "font": "builtin", "size": 14.0, "align": "center",
               "position": [3.0, 4.0], "color": {"r": 255, "g": 255, "b": 255, "a": 255}}),
    ));
    match parsed {
        Primitive::Text {
            text,
            size,
            align,
            position,
            ..
        } => {
            assert_eq!(text, "AB");
            assert_eq!(size, 14.0);
            assert_eq!(align, "center");
            assert_eq!(position, (3.0, 4.0));
        }
        other => panic!("Text 应解析为 Primitive::Text，实际 {other:?}"),
    }
    let bbox = object_bbox(&object(
        ObjectType::Text,
        json!({"text": "AB", "size": 14.0, "position": [3.0, 4.0]}),
    ))
    .expect("文本应有包围盒");
    assert_eq!((bbox.x, bbox.y), (3.0, 4.0));
    assert_eq!(bbox.w, 20.0);
}

#[test]
fn unimplemented_types_report_unsupported() {
    for object_type in [
        ObjectType::Retouch,
        ObjectType::Liquify,
        ObjectType::Instance,
        ObjectType::Group,
    ] {
        let parsed = parse_object(&object(object_type, json!({})));
        assert!(
            matches!(parsed, Primitive::Unsupported { .. }),
            "{object_type:?} 应报告 unsupported"
        );
    }
}

#[test]
fn adjustments_and_filters_dispatch() {
    let adjustment = object(
        ObjectType::Adjustment,
        json!({"adjustment_type": "saturation", "params": {"amount": 0.5}}),
    );
    match parse_object(&adjustment) {
        Primitive::Adjustment { kind, params } => {
            assert_eq!(kind, "saturation");
            assert_eq!(params["amount"], json!(0.5));
        }
        other => panic!("期望 Adjustment，得到 {other:?}"),
    }
    let filter = object(
        ObjectType::Filter,
        json!({"filter_name": "box_blur", "params": {"radius": 2}}),
    );
    match parse_object(&filter) {
        Primitive::Filter { name, params } => {
            assert_eq!(name, "box_blur");
            assert_eq!(params["radius"], json!(2));
        }
        other => panic!("期望 Filter，得到 {other:?}"),
    }
    let broken = object(ObjectType::Adjustment, json!({}));
    assert!(matches!(
        parse_object(&broken),
        Primitive::Unsupported { .. }
    ));
}

#[test]
fn colors_accept_linear_and_byte_forms() {
    assert_eq!(
        parse_color(&json!([0.1, 0.2, 0.3, 0.4])),
        [0.1, 0.2, 0.3, 0.4]
    );
    let byte = parse_color(&json!({"r": 255, "g": 0, "b": 0}));
    assert!((byte[0] - 1.0).abs() < 1e-6);
    assert_eq!(byte[3], 1.0, "缺省 alpha = 255");
    assert_eq!(parse_color(&json!(null)), [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn layer_bbox_is_union_of_object_bboxes() {
    let mut state = yanshi_core::DocumentState::empty();
    state.width = 100;
    state.height = 100;
    let layer = yanshi_core::Layer {
        id: "layer_1".to_owned(),
        name: "l".to_owned(),
        layer_type: yanshi_core::LayerType::Raster,
        parent_id: None,
        z_index: 0,
        blend_mode: "normal".to_owned(),
        opacity: 1.0,
        visible: true,
        locked: false,
        alpha_lock: false,
        clipping_mask: false,
        mask_id: None,
        transform: Transform::IDENTITY,
        medium: None,
        style: None,
        metadata: Value::Null,
        blobs: Vec::new(),
        created_by: "a1".to_owned(),
        updated_by: None,
        deleted_by: None,
    };
    state.layers.insert("layer_1".to_owned(), layer);
    let mut first = object(
        ObjectType::Shape,
        json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 10, "h": 10}}}),
    );
    first.id = "obj_a".to_owned();
    let mut second = object(
        ObjectType::Shape,
        json!({"geometry": {"kind": "rect", "bbox": {"x": 20, "y": 20, "w": 10, "h": 10}}}),
    );
    second.id = "obj_b".to_owned();
    state.objects.insert("obj_a".to_owned(), first);
    state.objects.insert("obj_b".to_owned(), second);
    assert_eq!(
        layer_bbox(&state, "layer_1"),
        Some(Bbox::new(0.0, 0.0, 30.0, 30.0))
    );
    assert_eq!(layer_bbox(&state, "layer_missing"), None);
}

#[test]
fn subpaths_json_roundtrip_is_bitwise_identity() {
    let geometry = json!({
        "fill_rule": "nonzero",
        "subpaths": [
            {"start": [0.1, -20.5], "closed": true, "segments": [
                {"op": "C", "c1": [1.25, 2.5], "c2": [3.75, 4.125], "to": [5.0, 6.0]},
                {"op": "L", "to": [0.1, -20.5]}
            ]},
            {"start": [7.0, 8.0], "closed": false, "segments": [
                {"op": "L", "to": [9.5, 10.25]}
            ]}
        ]
    });
    let parsed = parse_path_subpaths(&geometry).expect("载荷应合法");
    let back = subpaths_to_json(&parsed.subpaths);
    let reparsed = parse_path_subpaths(&serde_json::json!({
        "fill_rule": parsed.fill_rule.as_str(),
        "subpaths": back,
    }))
    .expect("序列化产物应能被同一份解析吃回去");
    assert_eq!(reparsed.fill_rule, parsed.fill_rule);
    assert_eq!(reparsed.subpaths.len(), parsed.subpaths.len());
    for (a, b) in parsed.subpaths.iter().zip(reparsed.subpaths.iter()) {
        assert_eq!(a.start.0.to_bits(), b.start.0.to_bits());
        assert_eq!(a.start.1.to_bits(), b.start.1.to_bits());
        assert_eq!(a.closed, b.closed);
        assert_eq!(a.segments.len(), b.segments.len());
        for (sa, sb) in a.segments.iter().zip(b.segments.iter()) {
            match (*sa, *sb) {
                (PathSeg::Line { to: ta }, PathSeg::Line { to: tb }) => {
                    assert_eq!(ta.0.to_bits(), tb.0.to_bits());
                    assert_eq!(ta.1.to_bits(), tb.1.to_bits());
                }
                (
                    PathSeg::Cubic {
                        c1: a1,
                        c2: a2,
                        to: ta,
                    },
                    PathSeg::Cubic {
                        c1: b1,
                        c2: b2,
                        to: tb,
                    },
                ) => {
                    for (pa, pb) in [a1, a2, ta].iter().zip([b1, b2, tb].iter()) {
                        assert_eq!(pa.0.to_bits(), pb.0.to_bits());
                        assert_eq!(pa.1.to_bits(), pb.1.to_bits());
                    }
                }
                _ => panic!("段类型在往返中变了：{sa:?} → {sb:?}"),
            }
        }
    }
}
/// 第 1440 轮审计：`at_start`/`at_end` **存在但非数**曾被 `unwrap_or(默认)` 静默
#[test]
fn brightness_ramp_non_numeric_value_is_refused_not_defaulted() {
    let hash = format!("sha256:{}", "b".repeat(64));
    let base = |ramp: Value| {
        json!({
            "type": "bitmap", "blob_hash": hash,
            "source": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0},
            "width": 20, "height": 20,
            "brightness_ramp": ramp
        })
    };
    let err = parse_shape_texture(&base(json!({ "axis": "x", "at_start": "auto" })))
        .expect_err("at_start 是字符串 ⇒ 必须响亮拒绝，不许静默用默认 0 ✓");
    assert!(
        err.contains("at_start") && err.contains("必须是数字"),
        "要点名字段与类型要求：{err}"
    );
    let ok = parse_shape_texture(&base(json!({ "axis": "y" }))).unwrap();
    let (axis, at_start, at_end) = ok.brightness_ramp.expect("axis 给了就该有 ramp");
    assert_eq!((axis.as_str(), at_start, at_end), ("y", 0.0, 255.0));
}

#[test]
fn raster_patch_blend_marker_parses_and_unknown_is_loud() {
    let data = |blend: serde_json::Value| {
        let mut value = json!({
            "bitmap": {"blob_hash": format!("sha256:{}", "a".repeat(64)), "size": 16, "mime_type": "image/x-yanshi-raw"},
            "width": 2,
            "height": 2,
            "region": {"x": 5, "y": 6, "w": 2, "h": 2},
        });
        if !blend.is_null() {
            value["blend"] = blend;
        }
        value
    };
    let good = object(ObjectType::RasterPatch, data(serde_json::Value::Null));
    match parse_object(&good) {
        Primitive::RasterPatch { blend, .. } => {
            assert_eq!(blend, PatchBlend::SourceOver, "无标记必须是老语义");
        }
        other => panic!("期望 RasterPatch，得到 {other:?}"),
    }
    let erased = object(ObjectType::RasterPatch, data(json!("erase")));
    match parse_object(&erased) {
        Primitive::RasterPatch { blend, .. } => {
            assert_eq!(blend, PatchBlend::Erase);
        }
        other => panic!("期望 RasterPatch，得到 {other:?}"),
    }
    let unknown = object(ObjectType::RasterPatch, data(json!("multiply")));
    match parse_object(&unknown) {
        Primitive::Unsupported { reason } => {
            assert!(reason.contains("blend"), "未知算子必须响亮，实测：{reason}");
        }
        other => panic!("未知 blend 应落 Unsupported，得到 {other:?}"),
    }
    let mut raw = data(json!("erase"));
    raw["raw_develop"] = json!({"engine": "test"});
    let conflict = object(ObjectType::RasterPatch, raw);
    match parse_object(&conflict) {
        Primitive::Unsupported { reason } => {
            assert!(reason.contains("raw_develop"), "实测：{reason}");
        }
        other => panic!("erase + raw_develop 应被拒绝，得到 {other:?}"),
    }
}
