//! 新建文档、介质笔触、散落笔触与点列解析工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn kind_label(kind: &AtomKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{kind:?}"))
}

pub(super) fn root_identifier(workspace: &Workspace) -> String {
    match workspace.root_path() {
        Some(root) => {
            let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            let mut hex = String::with_capacity(64);
            for byte in Sha256::digest(canonical.to_string_lossy().as_bytes()) {
                hex.push_str(&format!("{byte:02x}"));
            }
            format!("sha256:{hex}")
        }
        None => "in_memory".to_owned(),
    }
}

pub(super) fn write_new_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let doc_id = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    let root_id = root_identifier(ctx.workspace);
    let width = optional_count(args, "width")?.map(|value| value.clamp(1, 65536) as u32);
    let height = optional_count(args, "height")?.map(|value| value.clamp(1, 65536) as u32);
    let background = match args.get("background") {
        Some(value) if !value.is_null() => {
            let channel = |name: &str, fallback: i64| {
                value
                    .get(name)
                    .and_then(Value::as_i64)
                    .unwrap_or(fallback)
                    .clamp(0, 255)
            };
            json!({
                "r": channel("r", 255),
                "g": channel("g", 255),
                "b": channel("b", 255),
                "a": channel("a", 255),
            })
        }
        _ => json!({"r": 255, "g": 255, "b": 255, "a": 255}),
    };
    let mode: &str = match args.get("mode") {
        None | Some(Value::Null) => "open",
        Some(Value::String(value)) => match value.as_str() {
            "open" | "create" | "reset" => value.as_str(),
            _ => {
                return Err(err_detail!(
                    InvalidArgument,
                    "mode 只能是 open / create / reset（缺省 open：已存在⇒打开，不存在⇒新建）"
                ))
            }
        },
        Some(_) => {
            return Err(err_detail!(
                InvalidArgument,
                "mode 必须是字符串 open / create / reset（缺省 open）"
            ))
        }
    };
    // Creating a fresh document is allowed from any session; touching an
    // existing cross-document target (open / create / reset) needs scope.
    if ctx.workspace.document_exists(&doc_id) {
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &doc_id)?;
    }
    let mut reset_deleted = false;
    if mode != "open"
        && ctx.workspace.document_exists(&doc_id)
        && ctx.workspace.open_document(&doc_id).is_ok()
    {
        if mode == "create" {
            return Err(err_detail!(PreconditionFailed, format!("文档 {doc_id} 已存在 ⇒ 本次没有打开、也没有清空；要续画请用 mode=open（或不传 mode），要清空重建请用 mode=reset")));
        }
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &doc_id)?;
        ctx.workspace.delete_document(&doc_id)?;
        reset_deleted = true;
    }
    if ctx.workspace.document_exists(&doc_id) && ctx.workspace.open_document(&doc_id).is_ok() {
        let (existing_width, existing_height) = {
            let document = ctx.workspace.document_mut(&doc_id)?;
            let state = document.state();
            (state.width, state.height)
        };
        let blob_integrity = {
            const SCAN_CAP: usize = 4_096;
            let manifest = match ctx.workspace.document(&doc_id) {
                Some(document) => document.state().active_blob_manifest(),
                None => std::collections::BTreeSet::new(),
            };
            let referenced = manifest.len();
            let mut missing_sample: Vec<String> = Vec::new();
            let mut missing = 0usize;
            for (index, hash) in manifest.iter().enumerate() {
                if index >= SCAN_CAP {
                    break;
                }
                if !ctx.workspace.store().exists(hash) {
                    missing += 1;
                    if missing_sample.len() < 8 {
                        missing_sample.push(hash.to_string());
                    }
                }
            }
            json!({
                "referenced": referenced,
                "scanned": referenced.min(SCAN_CAP),
                "missing": missing,
                "missing_sample": missing_sample,
            })
        };
        let mut ignored = serde_json::Map::new();
        for key in ["width", "height", "background"] {
            if let Some(value) = args.get(key) {
                if !value.is_null() {
                    ignored.insert(key.to_owned(), value.clone());
                }
            }
        }
        let mut receipt = json!({
            "ok": true,
            "doc_id": doc_id,
            "root_id": root_id,
            "opened": true,
            "created": false,
            "mode": "open",
            "width": existing_width,
            "height": existing_height,
            "session_document": ctx.doc_id,
            "blob_integrity": blob_integrity,
            "note": "该 doc_id 已存在 ⇒ 本次是**打开**（内容未被清空 ✓）；要一块新画布请换 doc_id；要清空重建请用 mode=reset",
        });
        if !ignored.is_empty() {
            receipt["ignored"] = Value::Object(ignored);
        }
        return Ok(receipt);
    }
    let need = |name: &str, value: Option<u32>| -> Result<u32> {
        value.ok_or_else(|| {
            err_detail!(InvalidArgument, format!("new_document 新建画布时需要 {name} ✓（例如 1024）；若只是想打开已存在的文档，本参数可不传 ✓"))
        })
    };
    let mut request =
        crate::document::NewDocument::new(&doc_id, need("width", width)?, need("height", height)?);
    request.background = background;
    ctx.workspace
        .create_document(request, &ctx.actor, &ctx.session)
        .map_err(|error| {
            let detail = error.context.detail.clone().unwrap_or_default();
            if detail.contains("已打开") {
                err_detail!(PreconditionFailed, format!("文档 {doc_id} 已经打开 ⇒ 换一个 doc_id 就是一块新画布（例如 {doc_id}-2）；本工具不会清空已存在的文档"))
                .with_atom(error.context.atom_id.clone().unwrap_or_default())
            } else {
                error
            }
        })?;
    let default_layer = "layer_default";
    let mut receipt = json!({
        "doc_id": doc_id,
        "root_id": root_id,
        "mode": mode,
        "created": true,
        "opened": false,
        "width": width,
        "height": height,
        "blank": true,
        "default_layer": default_layer,
        "session_document": ctx.doc_id,
        "next": format!(
            "后续请求请把 ?doc={} 换成 ?doc={}（会话归属在客户端；本工具不会替你切）",
            ctx.doc_id, doc_id
        ),
    });
    if reset_deleted {
        receipt["reset"] = json!(true);
    }
    Ok(receipt)
}

pub(super) fn parse_symmetry_arg(args: &Value) -> Result<yanshi_render::Symmetry> {
    let name = optional_str(args, "symmetry").unwrap_or_else(|| "none".to_owned());
    match name.as_str() {
        "none" => Ok(yanshi_render::Symmetry::None),
        "vertical" => Ok(yanshi_render::Symmetry::Vertical),
        "horizontal" => Ok(yanshi_render::Symmetry::Horizontal),
        other => Err(err_detail!(
            InvalidArgument,
            format!("symmetry 只支持 none／vertical／horizontal（给了 {other}）")
        )),
    }
}

pub(super) fn mirror_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    symmetry: yanshi_render::Symmetry,
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = match symmetry {
                yanshi_render::Symmetry::Vertical => (w - 1 - x, y),
                yanshi_render::Symmetry::Horizontal => (x, h - 1 - y),
                yanshi_render::Symmetry::None => (x, y),
            };
            let dst = (y * w + x) * 4;
            let src = (sy * w + sx) * 4;
            if src + 4 <= rgba.len() && dst + 4 <= out.len() {
                out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
            }
        }
    }
    out
}

pub(super) type DenseStrokeGradient = (Vec<(f64, f64, f64)>, Vec<[f32; 4]>);

pub(super) fn medium_gradient_points(
    points: &[(f64, f64, f64)],
    color: [f32; 4],
    to: [u8; 3],
    mixing: yanshi_render::color::ColorMixing,
) -> DenseStrokeGradient {
    let from = [
        (color[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[2] * 255.0).round().clamp(0.0, 255.0) as u8,
    ];
    const SUBDIVISIONS: usize = 24;
    let mut dense_points: Vec<(f64, f64, f64)> = Vec::with_capacity(points.len() * SUBDIVISIONS);
    let mut dense_colors: Vec<[f32; 4]> = Vec::with_capacity(points.len() * SUBDIVISIONS);
    let total = points.len().saturating_sub(1).max(1) as f32;
    for (index, point) in points.iter().enumerate() {
        if index > 0 {
            let previous = points[index - 1];
            for step in 1..SUBDIVISIONS {
                let t = step as f64 / SUBDIVISIONS as f64;
                dense_points.push((
                    previous.0 + (point.0 - previous.0) * t,
                    previous.1 + (point.1 - previous.1) * t,
                    previous.2 + (point.2 - previous.2) * t,
                ));
                dense_colors.push(mixed_color(
                    mixing,
                    from,
                    to,
                    ((index - 1) as f32 + t as f32) / total,
                    color[3],
                ));
            }
        }
        dense_points.push(*point);
        dense_colors.push(mixed_color(
            mixing,
            from,
            to,
            index as f32 / total,
            color[3],
        ));
    }
    (dense_points, dense_colors)
}

pub(super) fn mixed_color(
    mixing: yanshi_render::color::ColorMixing,
    from: [u8; 3],
    to: [u8; 3],
    t: f32,
    alpha: f32,
) -> [f32; 4] {
    let mixed = yanshi_render::color::mix_colors(mixing, from, to, t.clamp(0.0, 1.0));
    [
        f32::from(mixed[0]) / 255.0,
        f32::from(mixed[1]) / 255.0,
        f32::from(mixed[2]) / 255.0,
        alpha,
    ]
}

pub(super) fn write_medium_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let medium = require_str(args, "medium")?;
    let raw_points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "points 必须是数组：[[x,y], [x,y,pressure?], ...]"
            )
        })?;
    let mut points = Vec::with_capacity(raw_points.len());
    for (index, item) in raw_points.iter().enumerate() {
        let pair = item.as_array().ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("第 {index} 个点不是数组 ⇒ 应形如 [x, y] 或 [x, y, pressure]")
            )
        })?;
        let x = pair
            .first()
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("第 {index} 个点缺 x")))?;
        let y = pair
            .get(1)
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("第 {index} 个点缺 y")))?;
        let pressure = pair.get(2).and_then(Value::as_f64).unwrap_or(1.0);
        points.push((x, y, pressure));
    }
    let size_requested = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    let max_dab = yanshi_medium_host::MEDIUMS
        .iter()
        .find(|spec| spec.id == medium.as_str())
        .map(|spec| spec.max_dab as f64);
    let size = match max_dab {
        Some(cap) if size_requested > cap => cap,
        _ => size_requested,
    };
    let size_clamped = size < size_requested;
    let load = args.get("load").and_then(Value::as_f64).unwrap_or(1.0);
    let wetness = args.get("wetness").and_then(Value::as_f64).unwrap_or(0.4);
    let texture = args.get("texture").and_then(Value::as_f64).unwrap_or(0.0);
    let points = if optional_bool(args, "smooth").unwrap_or(false) {
        smooth_stroke_points(&points)
    } else {
        points
    };
    let color_space = parse_color_space_arg(args)?;
    let color = match args.get("color") {
        Some(value) if !value.is_null() => {
            let bytes = brush_color_to_srgb_bytes_with_space(value, color_space)?;
            [
                f32::from(bytes[0]) / 255.0,
                f32::from(bytes[1]) / 255.0,
                f32::from(bytes[2]) / 255.0,
                value
                    .get("a")
                    .and_then(Value::as_f64)
                    .map(|v| (v / 255.0) as f32)
                    .unwrap_or(1.0),
            ]
        }
        _ => [0.0, 0.0, 0.0, 1.0],
    };
    let (planned, _, _) = yanshi_medium_host::plan_region(&points, size)?;
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            (
                document.state().width as f64,
                document.state().height as f64,
            )
        })
        .unwrap_or((0.0, 0.0));
    let inside = |span: (f64, f64), limit: f64| -> f64 {
        let (start, length) = span;
        (start + length).min(limit).max(start).min(limit) - start.max(0.0)
    };
    let inside_area = if canvas_width > 0.0 && canvas_height > 0.0 {
        inside((planned.x, planned.w), canvas_width) * inside((planned.y, planned.h), canvas_height)
    } else {
        planned.w * planned.h
    };
    let outside_fraction = if planned.w * planned.h > 0.0 {
        (1.0 - inside_area / (planned.w * planned.h)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let base = ctx
        .workspace
        .render_region_raw(&ctx.doc_id, planned)
        .ok()
        .map(|(width, height, pixels)| {
            if width as usize == planned.w as usize && height as usize == planned.h as usize {
                pixels
            } else {
                Vec::new()
            }
        })
        .filter(|pixels| !pixels.is_empty());

    let (points, point_colors) = match args.get("color_to") {
        Some(value) if !value.is_null() => {
            let bytes = brush_color_to_srgb_bytes_with_space(value, color_space)?;
            let mixing = yanshi_render::color::ColorMixing::parse(
                args.get("color_mixing")
                    .and_then(Value::as_str)
                    .unwrap_or("rgb"),
            )
            .unwrap_or(yanshi_render::color::ColorMixing::Rgb);
            let (dense_points, colors) =
                medium_gradient_points(&points, color, [bytes[0], bytes[1], bytes[2]], mixing);
            (dense_points, Some(colors))
        }
        _ => (points, None),
    };

    let (region, rgba) = yanshi_medium_host::paint_stroke_over(
        &medium,
        &points,
        yanshi_medium_host::StrokeSettings {
            size,
            color,
            load,
            wetness,
            texture,
            point_colors,
        },
        base.as_deref(),
    )?;
    let mut rgba = rgba;
    let clip_id = optional_str(args, "clip_to_selection").filter(|id| !id.trim().is_empty());
    let mut painted_pixels_raw = None;
    if let Some(id) = clip_id.as_deref() {
        let before = count_painted_and_delta(base.as_deref(), &rgba);
        painted_pixels_raw = Some(before.painted);
        clip_straight_rgba_to_selection(
            ctx,
            id,
            region.x,
            region.y,
            region.w as usize,
            region.h as usize,
            &mut rgba,
        )?;
    }
    let symmetry = parse_symmetry_arg(args)?;
    let composite = ctx.workspace.store().put(&rgba)?;
    let spec = yanshi_medium_host::spec(&medium).expect("paint_stroke 已经校验过介质名");
    let object_id = optional_str(args, "object_id");
    let mut import_args = json!({
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": region.x, "y": region.y, "w": region.w, "h": region.h},
        "medium": {"id": spec.id, "version": spec.version},
    });
    if let Some(object_id) = object_id {
        import_args["object_id"] = json!(object_id);
    }
    let mut value = write_import_image(ctx, &import_args)?;
    for (key, source) in [
        ("color", args.get("color")),
        ("color_to", args.get("color_to")),
    ] {
        if let Some(source) = source.filter(|value| !value.is_null()) {
            if let Some(alpha) = hex_alpha_dropped(source) {
                let note = format!(
                    "`{key}` 用的 `#RRGGBBAA` 带半透明 alpha（{alpha}/255）⇒ 介质颜色只取 RGB，\
                     这个 alpha **被忽略**（画面不会变透明）；透明度请用 `opacity` 参数"
                );
                push_warning(&mut value, note);
            }
        }
    }
    if symmetry != yanshi_render::Symmetry::None {
        let mut mirrored = mirror_rgba(&rgba, planned.w as u32, planned.h as u32, symmetry);
        if let Some(id) = clip_id.as_deref() {
            let mirrored_origin = match symmetry {
                yanshi_render::Symmetry::Vertical => {
                    (canvas_width - planned.x - planned.w, planned.y)
                }
                _ => (planned.x, canvas_height - planned.y - planned.h),
            };
            clip_straight_rgba_to_selection(
                ctx,
                id,
                mirrored_origin.0,
                mirrored_origin.1,
                planned.w as usize,
                planned.h as usize,
                &mut mirrored,
            )?;
        }
        let mirrored_blob = ctx.workspace.store().put(&mirrored)?;
        let mirrored_region = match symmetry {
            yanshi_render::Symmetry::Vertical => json!({
                "x": canvas_width - planned.x - planned.w,
                "y": planned.y,
                "w": planned.w,
                "h": planned.h,
            }),
            _ => json!({
                "x": planned.x,
                "y": canvas_height - planned.y - planned.h,
                "w": planned.w,
                "h": planned.h,
            }),
        };
        let mut mirrored_args = json!({
            "layer_id": layer_id,
            "bitmap": {
                "blob_hash": mirrored_blob.to_string(),
                "size": mirrored.len(),
                "mime_type": "image/x-yanshi-raw",
            },
            "region": mirrored_region,
            "medium": {"id": spec.id, "version": spec.version},
        });
        if let Some(object_id) = optional_str(args, "object_id") {
            mirrored_args["object_id"] = json!(format!("{object_id}_mirror"));
        }
        write_import_image(ctx, &mirrored_args)?;
        value["symmetry"] = json!(format!("{symmetry:?}").to_ascii_lowercase());
    }
    value["medium"] = json!({"id": spec.id, "version": spec.version});
    value["dabs"] = json!(points.len());
    let PaintedDelta {
        painted: painted_pixels,
        delta_max: paint_delta,
        footprint: ink_footprint_pixels,
        mass: ink_mass,
        distribution: paint_distribution,
    } = count_painted_and_delta(base.as_deref(), &rgba);
    value["size_requested"] = json!(size_requested);
    value["size_used"] = json!(size);
    if size_clamped {
        value["size_clamped"] = json!(true);
        value["size_clamp_note"] = json!(format!(
            "请求 size={size_requested} 超过介质的单枚 dab 上限 {} ⇒ 已按上限落笔；\n                 \
             所以 `dirty_bbox` 的尺寸按 {} 算，不是按请求值算（第 1416 轮修：以前返回的包围盒比真实落墨大）",
            max_dab.unwrap_or(f64::NAN),
            size
        ));
        let warning = format!(
            "请求 size={size_requested} 超过上限 {} ⇒ 已夹紧到 size_used={size} 落笔",
            max_dab.unwrap_or(f64::NAN)
        );
        push_warning(&mut value, warning);
    }
    value["painted_pixels"] = json!(painted_pixels);
    value["painted_pixels_raw"] = json!(painted_pixels_raw.unwrap_or(painted_pixels));
    if let Some(id) = clip_id {
        value["clip_to_selection"] = json!(id);
        value["painted_pixels_clipped"] = json!(painted_pixels);
    }
    value["paint_delta"] = json!(paint_delta);
    value["paint_delta_median"] = json!(paint_distribution.median);
    value["paint_delta_p90"] = json!(paint_distribution.p90);
    value["paint_delta_p99"] = json!(paint_distribution.p99);
    value["changed_pixels"] = json!(paint_distribution.changed_pixels);
    value["ink_footprint_pixels"] = json!(ink_footprint_pixels);
    value["ink_mass"] = json!(ink_mass);
    let (landed_reason, landed) = landed_reason(
        painted_pixels as u64,
        ink_footprint_pixels as u64,
        u64::from(paint_delta),
    );
    value["landed"] = json!(landed);
    value["landed_reason"] = json!(landed_reason);
    value["applied"] = applied_echo(ctx, args);

    value["canvas"] = json!({"width": canvas_width, "height": canvas_height});
    value["outside_fraction"] = json!((outside_fraction * 1000.0).round() / 1000.0);
    if outside_fraction > 0.5 {
        value["coordinate_warning"] = json!(format!(
            "这一笔有 {:.0}% 落在画布之外（画布 {}×{}，这笔的范围 x={} y={} w={} h={}）\
             ⇒ 多半是**坐标空间不一致**：请按画布尺寸给坐标，或先取一次 get_document 确认尺寸",
            outside_fraction * 100.0,
            canvas_width,
            canvas_height,
            planned.x,
            planned.y,
            planned.w,
            planned.h,
        ));
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeltaDistribution {
    /// 改了的像素里，差值的中位值（p50）。
    pub median: u8,
    /// 改了的像素里，差值的 p90。
    pub p90: u8,
    /// 改了的像素里，差值的 p99。
    pub p99: u8,
    /// 改了的像素数（delta > 0 的像素数）。
    pub changed_pixels: u32,
}

pub(crate) fn delta_distribution(hist: &[u32; 256]) -> DeltaDistribution {
    let total: u32 = hist.iter().skip(1).sum();
    if total == 0 {
        return DeltaDistribution::default();
    }
    let quantile = |pct: u32| -> u8 {
        let mut cumulative: u32 = 0;
        for (d, count) in hist.iter().enumerate().skip(1) {
            cumulative += count;
            if cumulative * 100 >= total * pct {
                return d as u8;
            }
        }
        255
    };
    DeltaDistribution {
        median: quantile(50),
        p90: quantile(90),
        p99: quantile(99),
        changed_pixels: total,
    }
}

pub(crate) struct PaintedDelta {
    /// 逐字节不同的像素数（与旧口径一致）。
    pub painted: usize,
    /// 单通道最大差值（与旧口径一致）。
    pub delta_max: u8,
    /// 产出里 alpha 非零的像素数（与旧口径一致）。
    pub footprint: usize,
    /// 落墨像素的 alpha 字节之和（与旧口径一致）。
    pub mass: u64,
    /// 差值分布（新增；同一遍遍历算出）。
    pub distribution: DeltaDistribution,
}

pub(super) fn count_painted_and_delta(base: Option<&[u8]>, produced: &[u8]) -> PaintedDelta {
    let mut painted = 0usize;
    let mut delta_max = 0u8;
    let mut footprint = 0usize;
    let mut mass = 0u64;
    let mut hist = [0u32; 256];
    for (index, pixel) in produced.chunks_exact(4).enumerate() {
        if pixel[3] == 0 {
            continue;
        }
        let at = index * 4;
        let before = base.and_then(|pixels| pixels.get(at..at + 4));
        let is_painted = match base {
            Some(_) => before.is_none_or(|old| old != pixel),
            None => pixel.iter().any(|byte| *byte != 0),
        };
        if is_painted {
            painted += 1;
        }
        if pixel[3] != 0 {
            footprint += 1;
            mass += u64::from(pixel[3]);
        }
        let mut pixel_delta: u8 = 0;
        for channel in 0..3 {
            let old = before.map_or(255, |bytes| bytes[channel]);
            let alpha = i32::from(pixel[3]);
            let base_c = i32::from(old);
            let composited = (i32::from(pixel[channel]) * alpha + base_c * (255 - alpha)) / 255;
            let diff = (composited - base_c).unsigned_abs().min(255) as u8;
            delta_max = delta_max.max(diff);
            pixel_delta = pixel_delta.max(diff);
        }
        if pixel_delta > 0 {
            hist[pixel_delta as usize] += 1;
        }
    }
    PaintedDelta {
        painted,
        delta_max,
        footprint,
        mass,
        distribution: delta_distribution(&hist),
    }
}

pub(super) fn scatter_next(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 11) as f64) / ((1u64 << 53) as f64)
}

pub(super) fn write_scatter_strokes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let brush = require_str(args, "brush")?;
    let seed = args.get("seed").and_then(Value::as_u64).ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "scatter_strokes 必须给 seed（同 seed ⇒ 同结果；不给就没法复现）".to_string()
        )
    })?;
    let count = args
        .get("count")
        .and_then(Value::as_f64)
        .unwrap_or(24.0)
        .clamp(1.0, 2000.0) as usize;
    let area = args.get("area").ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "缺少 area（应为 {x, y, w, h}）".to_string()
        )
    })?;
    let number = |key: &str, default: f64| area.get(key).and_then(Value::as_f64).unwrap_or(default);
    let (ax, ay, aw, ah) = (
        number("x", 0.0),
        number("y", 0.0),
        number("w", 100.0).max(1.0),
        number("h", 100.0).max(1.0),
    );
    let polygon: Vec<(f64, f64)> = args
        .get("area")
        .and_then(|value| value.get("points"))
        .and_then(Value::as_array)
        .map(|points| {
            points
                .iter()
                .filter_map(|point| {
                    let pair = point.as_array()?;
                    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                })
                .collect()
        })
        .unwrap_or_default();
    let polygon = if polygon.len() >= 3 {
        Some(polygon)
    } else {
        None
    };
    let (ax, ay, aw, ah) = match &polygon {
        Some(points) => {
            let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
            let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
            let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
            (
                min_x,
                min_y,
                (max_x - min_x).max(1.0),
                (max_y - min_y).max(1.0),
            )
        }
        None => (ax, ay, aw, ah),
    };
    let ink_mode = optional_str(args, "ink_mode");
    let ink_mode_key = ink_mode.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let default_ink_palette: Option<Vec<Value>> = match ink_mode_key.as_deref() {
        Some("splatter" | "泼墨" | "dian_tai" | "点苔") => {
            Some(vec![json!("#18191B"), json!("#2C2E32"), json!("#4A4E54")])
        }
        Some("pour" | "泼彩") => Some(vec![
            json!("huaqing"),
            json!("shilv"),
            json!("zheshi"),
            json!("#25282C"),
        ]),
        Some("snow_fleck" | "点雪" | "弹粉") => Some(vec![json!("gafen"), json!("#FAF8F2")]),
        Some("gold_fleck" | "洒金") => Some(vec![json!("nijin"), json!("#E2C068")]),
        None => None,
        Some(other) => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 scatter_strokes ink_mode「{other}」⇒ 可用：splatter（泼墨飞溅）/ pour（泼彩）/ dian_tai（焦墨点苔）/ snow_fleck（弹粉点雪）/ gold_fleck（洒金点）")
            ));
        }
    };
    let palette = args
        .get("palette")
        .and_then(Value::as_array)
        .cloned()
        .filter(|items| !items.is_empty())
        .or(default_ink_palette)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "palette 不能为空（给 [{r,g,b,a} 或 #rrggbb]，或指定 ink_mode）".to_string()
            )
        })?;
    let range = |key: &str, low: f64, high: f64| -> (f64, f64) {
        match args.get(key).and_then(Value::as_array) {
            Some(items) if items.len() >= 2 => (
                items[0].as_f64().unwrap_or(low),
                items[1].as_f64().unwrap_or(high),
            ),
            _ => (low, high),
        }
    };
    let (size_low, size_high) = range("size_range", 6.0, 18.0);
    let (opacity_low, opacity_high) = range("opacity_range", 0.4, 1.0);
    let direction = optional_str(args, "direction").unwrap_or_else(|| "random".to_string());
    let clip = optional_str(args, "clip_to_selection").filter(|id| !id.trim().is_empty());
    let fixed_angle = match direction.as_str() {
        "horizontal" => Some(0.0_f64),
        "vertical" => Some(std::f64::consts::FRAC_PI_2),
        "random" => None,
        other => Some(
            other
                .parse::<f64>()
                .map_err(|_| {
                    err_detail!(InvalidArgument, format!("direction 不认识 {other:?} ⇒ 用 horizontal / vertical / random，或 0..360 的角度数字（度）"))
                })?
                .to_radians(),
        ),
    };

    let mut state = seed;
    let mut placed = 0usize;
    let mut skipped_outside = 0usize;
    for _ in 0..count {
        ctx.check_cancelled()?;
        let mut x = ax + scatter_next(&mut state) * aw;
        let mut y = ay + scatter_next(&mut state) * ah;
        if let Some(points) = &polygon {
            let mut tries = 0;
            while tries < 64 && !yanshi_render::geometry::point_in_polygon(x, y, points) {
                x = ax + scatter_next(&mut state) * aw;
                y = ay + scatter_next(&mut state) * ah;
                tries += 1;
            }
            if !yanshi_render::geometry::point_in_polygon(x, y, points) {
                continue;
            }
        }
        let size = size_low + scatter_next(&mut state) * (size_high - size_low).max(0.0);
        let alpha = opacity_low + scatter_next(&mut state) * (opacity_high - opacity_low).max(0.0);
        let angle = fixed_angle.unwrap_or_else(|| scatter_next(&mut state) * std::f64::consts::TAU);
        let pick = palette
            [(scatter_next(&mut state) * palette.len() as f64) as usize % palette.len()]
        .clone();
        let norm_pick = normalize_chinese_color_value(&pick).0;
        let rgb = parse_colour_value(&norm_pick, "palette")?;
        let color = json!({
            "r": rgb[0] as f64,
            "g": rgb[1] as f64,
            "b": rgb[2] as f64,
            "a": ((rgb[3] as f64) * alpha).clamp(0.0, 255.0),
        });
        let length = (size * 1.2).max(4.0);
        let eff_size = match ink_mode_key.as_deref() {
            Some("pour" | "泼彩") => (size * 2.4).round() as i64,
            Some("snow_fleck" | "点雪" | "弹粉" | "gold_fleck" | "洒金") => {
                (size * 0.45).max(2.0).round() as i64
            }
            _ => size.round() as i64,
        };
        let mut stroke = json!({
            "layer_id": layer_id,
            "brush": brush,
            "points": [
                [x.round(), y.round(), 0.5],
                [(x + angle.cos() * length).round(), (y + angle.sin() * length).round(), 0.5],
            ],
            "size": eff_size.max(1),
            "color": color,
        });
        if let Some(tone) = args.get("ink_tone").filter(|v| !v.is_null()) {
            stroke["ink_tone"] = tone.clone();
        }
        if let Some(wet) = args.get("wet_ink").filter(|v| !v.is_null()) {
            stroke["wet_ink"] = wet.clone();
        } else if matches!(
            ink_mode_key.as_deref(),
            Some("splatter" | "泼墨" | "pour" | "泼彩")
        ) {
            stroke["wet_ink"] = json!({"water": 0.80, "bleed_radius_px": 7.0});
        }
        if let Some(id) = &clip {
            stroke["clip_to_selection"] = json!(id);
        }
        if let Some(points) = &polygon {
            let half = size / 2.0;
            let (x1, y1) = (x + angle.cos() * length, y + angle.sin() * length);
            let mut inside = true;
            for (px, py) in [
                (x - half, y - half),
                (x + half, y - half),
                (x - half, y + half),
                (x + half, y + half),
                (x1 - half, y1 - half),
                (x1 + half, y1 - half),
                (x1 - half, y1 + half),
                (x1 + half, y1 + half),
            ] {
                if !yanshi_render::geometry::point_in_polygon(px, py, points) {
                    inside = false;
                    break;
                }
            }
            if !inside {
                skipped_outside += 1;
                continue;
            }
        }
        placed += 1;
        write_brush_stroke(ctx, &stroke)?;
    }
    Ok(json!({
        "ok": true,
        "strokes": placed,
        "skipped_outside": skipped_outside,
        "seed": seed,
        "direction": direction,
        "clip_to_selection": clip.clone(),
        "execution": execution_report(ctx),
    }))
}

pub(super) fn brush_stroke_region(
    points: &[(f64, f64, f64)],
    size: Option<f64>,
) -> (i32, i32, i32, i32, usize, usize) {
    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;
    for (x, y, _) in points {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    let radius = size.unwrap_or(128.0) / 2.0 + 4.0;
    let x0 = (min_x - radius).floor() as i32;
    let y0 = (min_y - radius).floor() as i32;
    let x1 = (max_x + radius).ceil() as i32;
    let y1 = (max_y + radius).ceil() as i32;
    let width = (x1 - x0).max(1) as usize;
    let height = (y1 - y0).max(1) as usize;
    (x0, y0, x1, y1, width, height)
}

pub(crate) struct BrushPaint {
    /// 解析后的资产名 ✓（形如 `2B_pencil.myb` ✓）。
    pub(crate) name: String,
    /// 区域左上角 x（文档坐标；预览时即画布坐标 ✓）。
    pub(crate) x0: i32,
    /// 区域左上角 y ✓。
    pub(crate) y0: i32,
    /// 区域宽 ✓。
    pub(crate) width: usize,
    /// 区域高 ✓。
    pub(crate) height: usize,
    /// 区域内的 RGBA8 ✓。
    pub(crate) rgba: Vec<u8>,
    /// 实际调用引擎的步数 ✓。
    pub(crate) steps: usize,
    /// 真正落下的像素数 ✓（0 ⇒ 由 `paint_brush` 统一报错 ✓，不静默 ✓）。
    pub(crate) painted: usize,
    /// **这一笔最多把某个通道改了多少** ✓（0..255 ✓；**∴ 与 `painted` 互补 ✗**）。
    pub(crate) max_delta: u8,
    /// **差值分布** ✓（P-15）：与 `max_delta` 同一遍遍历算出，只统计改了的像素 ✓。
    pub(crate) delta_distribution: DeltaDistribution,
    /// **这一笔是否吃了底图** ✓（第 215 轮 ✓）：等值于
    pub(crate) fed_base: bool,
    /// **短笔触兜底提示**（反馈期 1：3.6a）✓：原路径撑不满一枚 dab 间距时，
    pub(crate) short_stroke_hint: Option<String>,
    /// **这一笔是不是纯橡皮擦除**（Y26-001 路线 B）：`true` ⇒ `rgba` 不是颜色，
    pub(crate) is_erase: bool,
    /// `brush_params` 覆盖诊断报告（无 `brush_params` 时为 `None`）。
    pub(crate) brush_params_report: Option<Value>,
}

pub(super) fn dtimes_from_times(times: &[Option<f64>]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::with_capacity(times.len());
    let mut previous_ms: Option<f64> = None;
    for time_ms in times {
        let seconds = match (*time_ms, previous_ms) {
            (Some(current), Some(previous)) => ((current - previous) / 1000.0).max(0.0),
            (Some(_), None) => 0.0,
            _ => -1.0,
        };
        if let Some(current) = time_ms {
            previous_ms = Some(*current);
        }
        out.push(seconds);
    }
    out
}

pub(super) fn parse_brush_point_times(args: &Value) -> Result<Vec<f64>> {
    let Some(raw) = args.get("points").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let times: Vec<Option<f64>> = raw.iter().map(extract_point_time_ms).collect();
    Ok(dtimes_from_times(&times))
}

pub(super) fn all_points_have_pressure(args: &Value) -> bool {
    match args.get("points").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => items
            .iter()
            .all(|item| item.as_array().and_then(|pair| pair.get(2)).is_some()),
        _ => false,
    }
}

pub(super) fn points_are_flat(points: &[(f64, f64, f64)]) -> bool {
    let Some(first) = points.first() else {
        return true;
    };
    const EPSILON: f64 = 0.06;
    points
        .iter()
        .all(|(_, _, pressure)| (pressure - first.2).abs() <= EPSILON)
}

pub(super) fn apply_humanize_envelope(points: &mut [(f64, f64, f64)]) {
    if points.len() < 2 {
        return;
    }
    let mut arc = vec![0.0_f64; points.len()];
    for i in 1..points.len() {
        let dx = points[i].0 - points[i - 1].0;
        let dy = points[i].1 - points[i - 1].1;
        arc[i] = arc[i - 1] + (dx * dx + dy * dy).sqrt();
    }
    let total = arc[points.len() - 1].max(1e-9);
    for (i, point) in points.iter_mut().enumerate() {
        let t = (arc[i] / total).clamp(0.0, 1.0);
        let head_span = (0.12 * total).clamp(1e-6, 24.0);
        let tail_span = (0.28 * total).clamp(1e-6, 56.0);
        let envelope = if t < 0.12 && arc[i] < head_span {
            ((arc[i] / head_span).powf(0.6)).max(0.12)
        } else if t > 0.72 && (total - arc[i]) < tail_span {
            (((total - arc[i]) / tail_span).powf(1.6)).max(0.06)
        } else {
            1.0
        };
        point.2 = (point.2 * envelope).clamp(0.0, 1.0);
    }
}

pub(super) fn expand_degenerate_points(
    points: Vec<(f64, f64, f64)>,
    size: Option<f64>,
) -> Vec<(f64, f64, f64)> {
    const EPSILON: f64 = 0.01;
    let Some(first) = points.first().copied() else {
        return points;
    };
    let degenerate = points
        .iter()
        .all(|(x, y, _)| (x - first.0).abs() <= EPSILON && (y - first.1).abs() <= EPSILON);
    if !degenerate || points.len() > 8 {
        return points;
    }
    let reach = size.unwrap_or(24.0).mul_add(0.6, 0.0).max(2.0);
    let pressure = first.2;
    const VERTICES: usize = 8;
    let arc_budget = 3.0 * reach;
    let radius =
        arc_budget / (2.0 * VERTICES as f64 * (std::f64::consts::PI / VERTICES as f64).sin());
    let phase = dot_phase(first.0, first.1);
    (0..VERTICES)
        .map(|i| {
            let angle = phase + (i as f64) * std::f64::consts::TAU / (VERTICES as f64);
            (
                first.0 + radius * angle.cos(),
                first.1 + radius * angle.sin(),
                pressure,
            )
        })
        .chain(std::iter::once({
            let angle = phase;
            (
                first.0 + radius * angle.cos(),
                first.1 + radius * angle.sin(),
                pressure,
            )
        }))
        .collect()
}

pub(super) fn dot_phase(x: f64, y: f64) -> f64 {
    let mut h = x.to_bits().wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= y.to_bits().wrapping_add(0x1656_67B1_9E37_79F9);
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= h >> 29;
    (h as f64 / u64::MAX as f64) * std::f64::consts::TAU
}

pub(super) fn parse_brush_points(args: &Value) -> Result<Vec<(f64, f64, f64)>> {
    brush_points_from_json(args.get("points"))
}

pub(super) fn brush_points_from_json(value: Option<&Value>) -> Result<Vec<(f64, f64, f64)>> {
    let raw_points = value
        .and_then(Value::as_array)
        .ok_or_else(|| missing("points"))?;
    if raw_points.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            "points 不能为空 ⇒ 至少给一个 [x, y, pressure]"
        ));
    }
    let mut points: Vec<(f64, f64, f64)> = Vec::new();
    for (index, raw) in raw_points.iter().enumerate() {
        let (x, y, pressure_raw) = if let Some(pair) = raw.as_array() {
            let x = pair.first().and_then(Value::as_f64).ok_or_else(|| {
                err_detail!(InvalidArgument, format!("points[{index}][0] 不是数字"))
            })?;
            let y = pair.get(1).and_then(Value::as_f64).ok_or_else(|| {
                err_detail!(InvalidArgument, format!("points[{index}][1] 不是数字"))
            })?;
            let pressure_raw = pair.get(2).and_then(Value::as_f64).unwrap_or(0.5);
            (x, y, pressure_raw)
        } else if let Some(obj) = raw.as_object() {
            let x = obj.get("x").and_then(Value::as_f64).ok_or_else(|| {
                err_detail!(InvalidArgument, format!("points[{index}].x 不是数字"))
            })?;
            let y = obj.get("y").and_then(Value::as_f64).ok_or_else(|| {
                err_detail!(InvalidArgument, format!("points[{index}].y 不是数字"))
            })?;
            let pressure_raw = obj.get("pressure").and_then(Value::as_f64).unwrap_or(0.5);
            (x, y, pressure_raw)
        } else {
            return Err(err_detail!(
                InvalidArgument,
                format!("points[{index}] 不是数组或对象 ⇒ 应为 [x, y, pressure] 或 [x, y, pressure, tilt_x, tilt_y]")
            ));
        };
        if !(0.0..=1.0).contains(&pressure_raw) {
            bail_invalid!("points[{index}] 的压力必须在 0..1（给了 {pressure_raw}）⇒ 越界不再静默夹紧，请改数字；若想表示「最重」，用 1.0");
        }
        points.push((x, y, pressure_raw));
    }
    Ok(points)
}
