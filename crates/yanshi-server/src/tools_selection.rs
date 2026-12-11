//! **选区工具**（`create_selection` / `delete_selection` + 它们用的 `selection_area_px`）。

use super::*;

fn normalize_bbox_shape(shape: &mut Value) -> Result<()> {
    let kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !matches!(kind, "rect" | "ellipse" | "circle") {
        return Ok(());
    }
    let Some(array) = shape.get("bbox").and_then(Value::as_array).cloned() else {
        return Ok(());
    };
    let reject = |why: String| {
        Err(crate::tools::err_detail!(InvalidArgument, format!("shape.bbox 数组写法必须是 [x, y, w, h] 四个有限数且 w、h > 0（{why}）；或者用平铺写法 {{kind, x, y, w, h}} ✓" )))
    };
    if array.len() != 4 {
        return reject(format!("得到 {} 个数", array.len()));
    }
    let mut n = [0.0_f64; 4];
    for (i, value) in array.iter().enumerate() {
        let Some(value) = value.as_f64() else {
            return reject(format!("第 {} 个不是数字：{value}", i + 1));
        };
        n[i] = value;
    }
    if !n.iter().all(|v| v.is_finite()) {
        return reject("含 NaN/Inf".to_owned());
    }
    if n[2] <= 0.0 || n[3] <= 0.0 {
        return reject(format!("w={}、h={}", n[2], n[3]));
    }
    let Some(object) = shape.as_object_mut() else {
        return Ok(());
    };
    object.remove("bbox");
    object.insert("x".to_owned(), json!(n[0]));
    object.insert("y".to_owned(), json!(n[1]));
    object.insert("w".to_owned(), json!(n[2]));
    object.insert("h".to_owned(), json!(n[3]));
    Ok(())
}

pub(super) fn write_create_selection(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let selection_id = require_str(args, "selection_id")?;
    #[allow(clippy::type_complexity)]
    let from_mask_shape: Option<(Value, f64, bool, Vec<String>, Vec<Value>)> =
        if let Some(mask_id) = optional_str(args, "from_mask") {
            let state = document_state(ctx)?;
            let mask = state.masks.get(&mask_id).ok_or_else(|| {
                crate::tools::err_detail!(ReferenceNotFound, format!("蒙版 {mask_id} 不存在"))
            })?;
            let blobs: Vec<String> = mask.blobs.iter().map(|b| b.to_string()).collect();
            let patches: Vec<Value> = mask
                .patches
                .iter()
                .filter_map(|p| serde_json::to_value(p).ok())
                .collect();
            Some((
                mask.shape.clone(),
                mask.feather,
                mask.invert,
                blobs,
                patches,
            ))
        } else {
            None
        };
    let mut shape = if let Some((s, _, _, _, _)) = &from_mask_shape {
        if args.get("shape").and_then(Value::as_object).is_some() {
            require_object(args, "shape")?.clone()
        } else {
            s.clone()
        }
    } else {
        require_object(args, "shape")?.clone()
    };
    if from_mask_shape.is_none() {
        let kind = shape
            .get("kind")
            .or_else(|| shape.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("rect");
        const KNOWN: [&str; 6] = ["rect", "ellipse", "circle", "polygon", "lasso", "path"];
        if !KNOWN.contains(&kind) && kind != "bitmap" {
            crate::tools::bail_invalid!("未知的选区形状 {kind:?} ⇒ 可用：rect／ellipse／polygon／bitmap （**建一个没人认领的选区比报错更坏**：之后 `clip_to_selection` 只会说「一支都没有」，看起来像调用方传错了 id）" );
        }
    }

    let bitmap_kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)
        == Some("bitmap");
    if bitmap_kind && shape.get("bbox").is_none() {
        let num = |k: &str| shape.get(k).and_then(Value::as_f64);
        let (w, h) = match (num("width"), num("height")) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => (w, h),
            _ => {
                let document = ctx.workspace.document(&ctx.doc_id);
                match document {
                    Some(d) => (d.state().width as f64, d.state().height as f64),
                    None => (0.0, 0.0),
                }
            }
        };
        if w > 0.0 && h > 0.0 {
            if let Some(obj) = shape.as_object_mut() {
                obj.insert(
                    "bbox".to_owned(),
                    json!([0, 0, w.round() as i64, h.round() as i64]),
                );
            }
        }
    }
    if shape.get("kind").and_then(Value::as_str).is_none()
        && shape.get("type").and_then(Value::as_str).is_none()
    {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "shape 必须带 kind（rect/ellipse/polygon/path），from_mask 时可省略".to_owned()
        ));
    }
    normalize_bbox_shape(&mut shape)?;
    let path_kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)
        == Some("path");
    if path_kind && shape.get("object_id").is_some() {
        if shape.get("subpaths").is_some() || shape.get("d").is_some() {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "shape 的 object_id 与 subpaths / d 只能给一个（二选一）".to_owned()
            ));
        }
        validate_mask_path_shape(ctx, &shape)?;
        let object_id = shape
            .get("object_id")
            .and_then(Value::as_str)
            .expect("上面已确认 object_id 存在")
            .to_owned();
        let state = document_state(ctx)?;
        let object = state
            .objects
            .get(&object_id)
            .expect("validate_mask_path_shape 已验存在性");
        let yanshi_render::object::Primitive::Shape {
            subpaths,
            fill_rule,
            ..
        } = yanshi_render::object::parse_object(object)
        else {
            unreachable!("validate_mask_path_shape 已验是 path 形状")
        };
        shape = json!({
            "kind": "path",
            "fill_rule": fill_rule.as_str(),
            "subpaths": yanshi_render::object::subpaths_to_json(&subpaths),
            "resolved_from": object_id,
        });
    }
    if path_kind && shape.get("object_id").is_none() {
        if let Some(d) = shape.get("d").and_then(Value::as_str).map(str::to_owned) {
            if shape.get("subpaths").is_some() {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "shape 的 d 与 subpaths 只能给一个（二选一）".to_owned()
                ));
            }
            let subpaths = super::tools_pathd::parse_svg_d(&d).map_err(|reason| {
                crate::tools::err_detail!(InvalidArgument, format!("shape 的 d 非法：{reason}"))
            })?;
            if let Some(obj) = shape.as_object_mut() {
                obj.insert("subpaths".to_owned(), subpaths);
                obj.remove("d");
            }
        }
        yanshi_render::object::parse_path_subpaths(&shape).map_err(|reason| {
            crate::tools::err_detail!(InvalidArgument, format!("shape 的 path 非法：{reason}"))
        })?;
    }
    let feather = args
        .get("feather")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            from_mask_shape
                .as_ref()
                .map(|(_, f, _, _, _)| *f)
                .unwrap_or(0.0)
        });
    if !(0.0..=512.0).contains(&feather) {
        crate::tools::bail_invalid!("feather 必须在 [0, 512] 内，得到 {feather}");
    }
    let mode = optional_str(args, "mode").unwrap_or_else(|| "new".to_owned());
    if !["new", "add", "subtract", "intersect"].contains(&mode.as_str()) {
        crate::tools::bail_invalid!("mode 必须是 new/add/subtract/intersect，得到 {mode}");
    }
    let mut payload = json!({
        "selection_id": selection_id,
        "shape": shape,
        "feather": feather,
        "mode": mode,
        "invert": args.get("invert").and_then(Value::as_bool).unwrap_or_else(|| {
            from_mask_shape
                .as_ref()
                .map(|(_, _, inv, _, _)| *inv)
                .unwrap_or(false)
        }),
    });
    if let Some(linked) = optional_str(args, "linked_layer") {
        payload["linked_layer"] = json!(linked);
    }
    if let Some((_, _, _, blobs, patches)) = &from_mask_shape {
        if !blobs.is_empty() {
            payload["refs"] = json!({ "blobs": blobs });
        }
        if !patches.is_empty() {
            payload["patches"] = Value::Array(patches.clone());
        }
    }
    if mode != "new" {
        let state = document_state(ctx)?;
        if let Some(existing) = state.selections.get(&selection_id) {
            if existing.is_deleted() {
                return Err(crate::tools::err_detail!(
                    PreconditionFailed,
                    format!("选区 {selection_id} 已删除，无法 mode={mode}")
                ));
            }
            let old_json = existing.shape.clone();
            let new_json = shape.clone();
            if let Some((bbox, blob_hash, png_len)) =
                merge_selection_shapes(ctx, &old_json, &new_json, &mode)?
            {
                shape = json!({"kind": "bitmap", "bbox": [bbox[0], bbox[1], bbox[2], bbox[3]],
                               "blob": blob_hash});
                payload["shape"] = shape.clone();
                payload["merged_from"] = json!(mode);
                payload["merged_bytes"] = json!(png_len);
            } else {
                crate::tools::bail_invalid!("mode={mode} 的合并结果是**空选区**（两个形状没有重叠或都是空的）⇒ 没有可提交的选区。若你要的是清空，请用 delete_selection。" );
            }
        }
    }
    let result = ctx.commit(AtomKind::CreateSelection, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_delete_selection(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let selection_id = require_str(args, "selection_id")?;
    let result = ctx.commit(AtomKind::Tombstone, json!({ "selection_id": selection_id }))?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn selection_area_px(ctx: &mut ToolContext<'_>, shape: &Value) -> (f64, bool) {
    let kind = shape.get("kind").and_then(Value::as_str).unwrap_or("");
    let source = shape.get("bbox").filter(|v| v.is_object()).unwrap_or(shape);
    let num = |key: &str| source.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    match kind {
        "rect" => (num("w") * num("h"), true),
        "ellipse" => (
            std::f64::consts::PI * (num("w") / 2.0) * (num("h") / 2.0),
            true,
        ),
        "bitmap" => {
            let Some(text) = shape
                .get("blob")
                .or_else(|| shape.get("blob_hash"))
                .and_then(Value::as_str)
            else {
                return (0.0, false);
            };
            let Ok(hash) = text.parse::<yanshi_core::BlobHash>() else {
                return (0.0, false);
            };
            let Ok(bytes) = ctx.workspace.store().get(&hash) else {
                return (0.0, false);
            };
            let dims = (
                shape.get("width").and_then(Value::as_u64).map(|v| v as u32),
                shape
                    .get("height")
                    .and_then(Value::as_u64)
                    .map(|v| v as u32),
            );
            let decoded = yanshi_render::png::decode_png_l8(&bytes)
                .or_else(|| {
                    yanshi_render::png::decode_png(&bytes).map(|(w, h, rgba)| {
                        let data = rgba.chunks(4).map(|px| px[3]).collect();
                        (w, h, data)
                    })
                })
                .or_else(|| {
                    let (w, h) = (dims.0?, dims.1?);
                    let want_rgba = (w as usize) * (h as usize) * 4;
                    let want_l8 = (w as usize) * (h as usize);
                    if bytes.len() == want_rgba {
                        Some((w, h, bytes.chunks(4).map(|px| px[3]).collect()))
                    } else if bytes.len() == want_l8 {
                        Some((w, h, bytes.clone()))
                    } else {
                        None
                    }
                });
            match decoded {
                Some((_, _, data)) => (data.iter().filter(|&&v| v > 0).count() as f64, true),
                None => (0.0, false),
            }
        }
        "polygon" | "lasso" => {
            let Some(points) = shape.get("points").and_then(Value::as_array) else {
                return (0.0, false);
            };
            let mut area = 0.0_f64;
            let mut count = 0usize;
            let mut previous: Option<(f64, f64)> = None;
            let mut first: Option<(f64, f64)> = None;
            for point in points {
                let Some(pair) = point.as_array() else {
                    return (0.0, false);
                };
                let (Some(x), Some(y)) = (
                    pair.first().and_then(Value::as_f64),
                    pair.get(1).and_then(Value::as_f64),
                ) else {
                    return (0.0, false);
                };
                if let Some((px, py)) = previous {
                    area += px * y - x * py;
                } else {
                    first = Some((x, y));
                }
                previous = Some((x, y));
                count += 1;
            }
            if count < 3 {
                return (0.0, false);
            }
            if let (Some((fx, fy)), Some((lx, ly))) = (first, previous) {
                area += lx * fy - fx * ly;
            }
            (area.abs() / 2.0, true)
        }
        _ => (0.0, false),
    }
}

fn affine_json_point(value: &mut Value, apply: &dyn Fn(f64, f64) -> (f64, f64)) {
    if let Some(arr) = value.as_array_mut() {
        if arr.len() == 2 {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                let (nx, ny) = apply(x, y);
                arr[0] = json!(nx);
                arr[1] = json!(ny);
            }
        }
    }
}

pub(super) fn write_transform_selection(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let selection_id_in = require_str(args, "selection_id")?;
    let state = document_state(ctx)?;
    let selection_id = if selection_id_in == "latest" {
        let mut ordered: Vec<(&String, &yanshi_core::Selection)> = state
            .selections
            .iter()
            .filter(|(_, s)| !s.is_deleted())
            .collect();
        ordered.sort_by(|a, b| a.1.created_by.as_str().cmp(b.1.created_by.as_str()));
        ordered.last().map(|(k, _)| (*k).clone()).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, "没有可变换的选区".to_owned())
        })?
    } else {
        selection_id_in.to_owned()
    };
    let sel = state.selections.get(&selection_id).ok_or_else(|| {
        crate::tools::err_detail!(ReferenceNotFound, format!("选区 {selection_id} 不存在"))
    })?;
    if sel.is_deleted() {
        return Err(crate::tools::err_detail!(
            ReferenceNotFound,
            format!("选区 {selection_id} 已删除")
        ));
    }

    let (dx, dy) = args
        .get("translate")
        .and_then(Value::as_array)
        .map(|a| {
            (
                a.first().and_then(Value::as_f64).unwrap_or(0.0),
                a.get(1).and_then(Value::as_f64).unwrap_or(0.0),
            )
        })
        .unwrap_or((0.0, 0.0));
    let (sx, sy) = args
        .get("scale")
        .and_then(Value::as_array)
        .map(|a| {
            (
                a.first().and_then(Value::as_f64).unwrap_or(1.0),
                a.get(1).and_then(Value::as_f64).unwrap_or(1.0),
            )
        })
        .unwrap_or((1.0, 1.0));
    if !sx.is_finite() || !sy.is_finite() || sx == 0.0 || sy == 0.0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "scale 必须是非零有限值".to_owned()
        ));
    }
    let rotate_deg = args
        .get("rotate_deg")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if !rotate_deg.is_finite() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "rotate_deg 必须是有限值".to_owned()
        ));
    }
    let theta = rotate_deg.to_radians();

    let shape = sel.shape.clone();
    let kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("rect");
    let bbox = selection_shape_bbox(&shape).ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            format!("选区 {selection_id} 的形状无法解析包围盒（kind={kind}）")
        )
    })?;
    let (px, py) = args
        .get("pivot")
        .and_then(Value::as_array)
        .map(|a| {
            (
                a.first()
                    .and_then(Value::as_f64)
                    .unwrap_or(bbox.0 + bbox.2 / 2.0),
                a.get(1)
                    .and_then(Value::as_f64)
                    .unwrap_or(bbox.1 + bbox.3 / 2.0),
            )
        })
        .unwrap_or((bbox.0 + bbox.2 / 2.0, bbox.1 + bbox.3 / 2.0));

    let m = selection_affine(dx, dy, sx, sy, theta, px, py);
    let apply =
        |x: f64, y: f64| -> (f64, f64) { (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]) };
    let new_feather = sel.feather * (sx.abs() * sy.abs()).sqrt();

    let is_bitmap = kind == "bitmap" || !sel.patches.is_empty();
    let new_shape: Value;
    let note: String;
    if is_bitmap {
        let (src_data, sw, sh, src_ox, src_oy): (Vec<u8>, usize, usize, f64, f64) = if kind
            == "bitmap"
        {
            let blob = shape.get("blob").and_then(Value::as_str).ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("选区 {selection_id} 是位图选区但缺少 blob")
                )
            })?;
            let src_mask = yanshi_render::selection::get_bitmap_mask(blob).ok_or_else(|| {
                crate::tools::err_detail!(
                    ReferenceNotFound,
                    format!("选区 {selection_id} 的位图 blob 未注册：{blob}")
                )
            })?;
            let (bx0, _, _, _) = bbox;
            (
                src_mask.data.clone(),
                src_mask.width as usize,
                src_mask.height as usize,
                bx0,
                bbox.1,
            )
        } else {
            let load_blob = |s: &str| {
                s.parse::<yanshi_core::BlobHash>()
                    .ok()
                    .and_then(|hash| ctx.workspace.store().get(&hash).ok())
            };
            let compiled = yanshi_render::selection::CompiledMask::build(
                sel,
                state.width as i32,
                state.height as i32,
                &load_blob,
            );
            let (bx0, by0, bw0, bh0) = bbox;
            let (ix0, iy0) = (bx0.floor() as i32, by0.floor() as i32);
            let (iw, ih) = (bw0.ceil() as usize, bh0.ceil() as usize);
            let mut data = vec![0u8; iw * ih];
            for y in 0..ih {
                for x in 0..iw {
                    data[y * iw + x] = (compiled.sample(ix0 + x as i32, iy0 + y as i32) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            (data, iw, ih, ix0 as f64, iy0 as f64)
        };
        let (bx0, by0, bw0, bh0) = bbox;
        let corners = [
            apply(bx0, by0),
            apply(bx0 + bw0, by0),
            apply(bx0 + bw0, by0 + bh0),
            apply(bx0, by0 + bh0),
        ];
        let (mut nx0, mut ny0, mut nx1, mut ny1) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for (cx, cy) in corners {
            nx0 = nx0.min(cx);
            ny0 = ny0.min(cy);
            nx1 = nx1.max(cx);
            ny1 = ny1.max(cy);
        }
        let (ix0, iy0) = (nx0.floor() as i32, ny0.floor() as i32);
        let (iw, ih) = ((nx1 - nx0).ceil() as i32, (ny1 - ny0).ceil() as i32);
        if iw <= 0 || ih <= 0 {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "变换后选区面积为 0".to_owned()
            ));
        }
        let inv = invert_affine(&m).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                "变换矩阵退化（行列式为 0），无法求逆".to_owned()
            )
        })?;
        let mut out = vec![0u8; (iw as usize) * (ih as usize)];
        for y in 0..ih as usize {
            for x in 0..iw as usize {
                let tx = ix0 as f64 + x as f64;
                let ty = iy0 as f64 + y as f64;
                let sx_f = inv[0] * tx + inv[1] * ty + inv[2] - src_ox;
                let sy_f = inv[3] * tx + inv[4] * ty + inv[5] - src_oy;
                out[y * iw as usize + x] =
                    bilinear_sample_u8_zero_fill(&src_data, sw, sh, sx_f, sy_f);
            }
        }
        let png =
            yanshi_render::png::encode_png_l8(iw as u32, ih as u32, &out).ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    "内存 PNG 编码失败（尺寸或缓冲长度不合法）"
                )
            })?;
        let blob_hash = ctx.workspace.store().put(&png)?;
        let blob_str = blob_hash.to_string();
        yanshi_render::selection::register_bitmap_mask(
            blob_str.clone(),
            Arc::new(yanshi_render::selection::DecodedBitmapMask {
                width: iw as u32,
                height: ih as u32,
                data: out,
            }),
        );
        let mut s = shape.clone();
        if let Some(obj) = s.as_object_mut() {
            obj.insert("kind".to_owned(), json!("bitmap"));
            obj.insert("bbox".to_owned(), json!([ix0, iy0, iw, ih]));
            obj.insert("blob".to_owned(), json!(blob_str.clone()));
        }
        new_shape = s;
        note = format!("位图逆向双线性重采样：{sw}x{sh} → {iw}x{ih}");
    } else if kind == "path" {
        let mut s = shape.clone();
        if let Some(subs) = s.get_mut("subpaths").and_then(Value::as_array_mut) {
            for sub in subs.iter_mut() {
                if let Some(start) = sub.get_mut("start") {
                    affine_json_point(start, &apply);
                }
                if let Some(segs) = sub.get_mut("segments").and_then(Value::as_array_mut) {
                    for seg in segs.iter_mut() {
                        for key in ["c1", "c2", "to"] {
                            if let Some(point) = seg.get_mut(key) {
                                affine_json_point(point, &apply);
                            }
                        }
                    }
                }
            }
        }
        new_shape = s;
        note = "几何精确变换（path 全部坐标点仿射，kind/fill_rule 保持）".to_owned();
    } else if theta.abs() < 1e-9 {
        let (x, y, w, h) = bbox;
        let (nx, ny) = apply(x, y);
        let (nx2, ny2) = apply(x + w, y + h);
        let (fx0, fx1) = (nx.min(nx2), nx.max(nx2));
        let (fy0, fy1) = (ny.min(ny2), ny.max(ny2));
        let mut s = shape.clone();
        if let Some(obj) = s.as_object_mut() {
            obj.insert("x".to_owned(), json!(fx0));
            obj.insert("y".to_owned(), json!(fy0));
            obj.insert("w".to_owned(), json!(fx1 - fx0));
            obj.insert("h".to_owned(), json!(fy1 - fy0));
            obj.remove("bbox");
            obj.remove("width");
            obj.remove("height");
            obj.remove("cx");
            obj.remove("cy");
            obj.remove("rx");
            obj.remove("ry");
        }
        new_shape = s;
        note = "几何精确变换（bbox 原地更新）".to_owned();
    } else {
        let pts = selection_shape_points(&shape, bbox).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("选区 {selection_id} 的形状不支持旋转变换（kind={kind}）")
            )
        })?;
        let new_pts: Vec<Value> = pts
            .iter()
            .map(|(x, y)| {
                let (nx, ny) = apply(*x, *y);
                json!([nx, ny])
            })
            .collect();
        let mut s = shape.clone();
        if let Some(obj) = s.as_object_mut() {
            obj.insert("kind".to_owned(), json!("polygon"));
            obj.remove("type");
            obj.insert("points".to_owned(), Value::Array(new_pts));
            obj.remove("x");
            obj.remove("y");
            obj.remove("w");
            obj.remove("h");
            obj.remove("width");
            obj.remove("height");
            obj.remove("bbox");
            obj.remove("cx");
            obj.remove("cy");
            obj.remove("rx");
            obj.remove("ry");
        }
        new_shape = s;
        note = format!(
            "旋转变换：{kind} → polygon（{} 顶点，零精度损失）",
            pts.len()
        );
    }

    let payload = json!({
        "selection_id": selection_id,
        "shape": new_shape,
        "feather": new_feather,
    });
    let result = ctx.commit(AtomKind::UpdateSelection, payload)?;
    Ok(json!({
        "ok": true,
        "selection_id": selection_id,
        "kind": if is_bitmap { "bitmap" } else { kind },
        "feather": new_feather,
        "note": note,
        "atom_seq": result.seq,
    }))
}

pub(super) fn write_select_opaque_pixels(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let selection_id = optional_str(args, "selection_id").unwrap_or_else(|| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("sel_opaque_{n}")
    });
    let min_alpha = args.get("min_alpha").and_then(Value::as_f64).unwrap_or(0.0);
    if !(0.0..=1.0).contains(&min_alpha) {
        crate::tools::bail_invalid!("min_alpha 必须在 [0, 1] 内，得到 {min_alpha}");
    }
    let binarize = args
        .get("binarize")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let close_pinholes = args
        .get("close_pinholes")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mode = optional_str(args, "mode").unwrap_or_else(|| "new".to_owned());
    let feather = args.get("feather").and_then(Value::as_f64).unwrap_or(0.0);

    let state = document_state(ctx)?;
    let canvas_w = state.width as usize;
    let canvas_h = state.height as usize;
    let region = yanshi_core::Bbox::new(0.0, 0.0, canvas_w as f64, canvas_h as f64);
    let (rw, rh, raw) = ctx
        .workspace
        .render_region_raw_layer(&ctx.doc_id, region, &layer_id)
        .map_err(|e| {
            crate::tools::err_detail!(
                ReferenceNotFound,
                format!("读取图层 {layer_id} 像素失败：{e}")
            )
        })?;
    let (rw, rh) = (rw as usize, rh as usize);
    if raw.len() < rw * rh * 4 {
        return Err(crate::tools::err_detail!(
            Degraded,
            format!(
                "render_region_raw_layer 返回字节不足：{rw}x{rh} 需要 {}，实际 {}",
                rw * rh * 4,
                raw.len()
            )
        ));
    }

    let min_a_u8 = (min_alpha * 255.0).round() as u8;
    let mut mask = vec![0u8; rw * rh];
    let mut any = false;
    for i in 0..rw * rh {
        let a = raw[i * 4 + 3];
        let v = if a < min_a_u8 {
            0
        } else if binarize {
            if a > 0 {
                255
            } else {
                0
            }
        } else {
            a
        };
        mask[i] = v;
        if v > 0 {
            any = true;
        }
    }
    if close_pinholes {
        pinhole_close(&mut mask, rw, rh);
    }

    let (bx, by, bw, bh, _blob_str, png_len, atom_seq) = commit_bitmap_selection(
        ctx,
        &selection_id,
        &mut mask,
        rw,
        rh,
        feather,
        &mode,
        false,
        false,
    )?;

    let mut selected_area = 0f64;
    for &v in &mask {
        selected_area += f64::from(v) / 255.0;
    }
    Ok(json!({
        "ok": true,
        "selection_id": selection_id,
        "bbox": [bx, by, bw, bh],
        "selected_area_px": selected_area,
        "any": any,
        "blob_bytes": png_len,
        "note": if binarize { "已硬二值化（不推荐：边缘有 1px 误差）" } else { "alpha 直接映射（无二值化）" },
        "atom_seq": atom_seq,
    }))
}
