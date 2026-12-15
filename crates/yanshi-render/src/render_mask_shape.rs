//! 对象指纹、形状覆盖率、图层蒙版、选区裁剪与瓦片提取辅助。

use super::*;

/// **缓存指纹**（第 551 轮）：内容变 ⇒ 指纹必须变。
pub fn object_fingerprint(object: &yanshi_core::Object) -> String {
    if object.object_type == yanshi_core::ObjectType::RasterPatch {
        let known = [
            "bitmap",
            "height",
            "width",
            "region",
            "layer_id",
            "object_id",
            "refs",
            "type",
            "blend",
        ];
        let only_known = object
            .data
            .as_object()
            .map(|map| map.keys().all(|key| known.contains(&key.as_str())))
            .unwrap_or(false);
        if only_known {
            let region = object.data.get("region");
            let num = |key: &str| {
                region
                    .and_then(|r| r.get(key))
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(f64::NAN)
            };
            let blob_hash = object
                .data
                .get("bitmap")
                .and_then(|b| b.get("blob_hash"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-");
            let blend = object
                .data
                .get("blend")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("source-over");
            return format!(
                "{}:{:?}:{blob_hash}:{}:{}:{}:{}:{:?}:{blend}",
                object.id,
                object.current_version,
                num("x"),
                num("y"),
                num("w"),
                num("h"),
                object.transform.matrix
            );
        }
    }
    format!(
        "{}:{:?}:{}:{:?}",
        object.id, object.current_version, object.data, object.transform.matrix
    )
}

/// 解析文档背景色（`{"r": 0-255, ...}`）。
pub fn parse_background(value: &Value) -> Option<[u8; 4]> {
    let object = value.as_object()?;
    let channel = |key: &str, default: u8| {
        object
            .get(key)
            .and_then(Value::as_u64)
            .unwrap_or(default as u64) as u8
    };
    if !object.contains_key("r") && !object.contains_key("g") && !object.contains_key("b") {
        return None;
    }
    Some([
        channel("r", 255),
        channel("g", 255),
        channel("b", 255),
        channel("a", 255),
    ])
}

/// 由形状参数构造覆盖率。
pub fn shape_coverage(kind: ShapeKind, bbox: Bbox, points: &[(f64, f64)]) -> Coverage {
    shape_coverage_in(kind, bbox, points, &bbox)
}

/// 形状覆盖率，**只生成与 `clip` 相交的像素**。
pub fn shape_coverage_in(
    kind: ShapeKind,
    bbox: Bbox,
    points: &[(f64, f64)],
    clip: &Bbox,
) -> Coverage {
    if env_render_probe() {
        let (tag, covered) = match kind {
            ShapeKind::Rect => ("Rect", "rect"),
            ShapeKind::Ellipse => ("Ellipse", "ellipse"),
            ShapeKind::Polygon => {
                if points.len() >= 3 {
                    ("Polygon", "polygon")
                } else {
                    ("Polygon<3", "rect")
                }
            }
            ShapeKind::Path => ("Path", "none"),
        };
        eprintln!(
            "PROBE shape 类型：{tag} 实际={covered} points={} 面积={:.0}",
            points.len(),
            (bbox.w * bbox.h).max(0.0)
        );
    }
    match kind {
        ShapeKind::Rect => rect_coverage_clipped(bbox, clip),
        ShapeKind::Ellipse => ellipse_coverage_clipped(bbox, 4, clip),
        ShapeKind::Polygon => {
            if points.len() >= 3 {
                polygon_coverage_clipped(points, 4, clip)
            } else {
                rect_coverage_clipped(bbox, clip)
            }
        }
        ShapeKind::Path => Coverage::empty(),
    }
}

/// 蒙版形状是否以 `object_id` 引用一个 path 对象（二期：mask 源 = path）。
pub fn mask_shape_is_path_reference(shape: &Value) -> bool {
    shape.get("kind").and_then(Value::as_str) == Some("path")
        && shape.get("object_id").and_then(Value::as_str).is_some()
}

/// 蒙版 `kind = "path"` 形状的覆盖率（二期：mask 源 = path）。
pub fn mask_path_coverage(
    state: &DocumentState,
    shape: &Value,
    clip: &Bbox,
) -> std::result::Result<Coverage, String> {
    let inline = shape.get("subpaths");
    let object_id = shape.get("object_id").and_then(Value::as_str);
    let (subpaths, fill_rule) = match (inline, object_id) {
        (Some(_), Some(_)) => {
            return Err("subpaths 与 object_id 同时给出（只能给一个）".to_owned());
        }
        (Some(_), None) => {
            let parsed = crate::object::parse_path_subpaths(shape)
                .map_err(|reason| format!("内联 subpaths 非法：{reason}"))?;
            (parsed.subpaths, parsed.fill_rule)
        }
        (None, Some(id)) => {
            let Some(object) = state.objects.get(id) else {
                return Err(format!("引用的对象 {id} 不存在"));
            };
            if object.deleted_by.is_some() {
                return Err(format!("引用的对象 {id} 已被删除"));
            }
            match crate::object::parse_object(object) {
                crate::object::Primitive::Shape {
                    kind: crate::object::ShapeKind::Path,
                    subpaths,
                    fill_rule,
                    ..
                } => (subpaths, fill_rule),
                _ => {
                    return Err(format!(
                        "引用的对象 {id} 不是 path 形状（蒙版 path 源只认 draw_shape 建的 kind=path 对象）"
                    ));
                }
            }
        }
        (None, None) => {
            return Err("既没有 subpaths 也没有 object_id".to_owned());
        }
    };
    Ok(crate::geometry::path_coverage_clipped(
        &subpaths, 4, clip, fill_rule,
    ))
}

/// 由蒙版 `shape` 字段构造覆盖率（支持 `{"kind": "rect"|"ellipse"|"polygon", ...}`；
pub fn coverage_from_shape(shape: &Value) -> Coverage {
    if shape.get("kind").and_then(Value::as_str) == Some("path") {
        if let Ok(parsed) = crate::object::parse_path_subpaths(shape) {
            if let Some((x, y, w, h)) = crate::object::path_control_bbox(&parsed.subpaths) {
                return crate::geometry::path_coverage_clipped(
                    &parsed.subpaths,
                    4,
                    &Bbox::new(x, y, w, h),
                    parsed.fill_rule,
                );
            }
        }
        return Coverage::empty();
    }
    let (kind, bbox, points) = parse_shape_coverage(shape);
    shape_coverage(kind, bbox, &points)
}

pub(super) fn coverage_from_shape_clipped(shape: &Value, clip: &Bbox) -> Coverage {
    if shape.get("kind").and_then(Value::as_str) == Some("path") {
        if let Ok(parsed) = crate::object::parse_path_subpaths(shape) {
            return crate::geometry::path_coverage_clipped(
                &parsed.subpaths,
                4,
                clip,
                parsed.fill_rule,
            );
        }
        return Coverage::empty();
    }
    let (kind, bbox, points) = parse_shape_coverage(shape);
    shape_coverage_in(kind, bbox, &points, clip)
}

pub(super) fn parse_shape_coverage(shape: &Value) -> (ShapeKind, Bbox, Vec<(f64, f64)>) {
    let kind = match shape.get("kind").and_then(Value::as_str) {
        Some("ellipse") | Some("circle") => ShapeKind::Ellipse,
        Some("polygon") | Some("lasso") => ShapeKind::Polygon,
        _ => ShapeKind::Rect,
    };
    let bbox = shape
        .get("bbox")
        .and_then(Bbox::from_value)
        .or_else(|| Bbox::from_value(shape))
        .unwrap_or_else(|| Bbox::new(0.0, 0.0, 0.0, 0.0));
    let mut points = Vec::new();
    if let Some(array) = shape.get("points").and_then(Value::as_array) {
        for item in array {
            if let Some(pair) = item.as_array() {
                if pair.len() >= 2 {
                    if let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) {
                        points.push((x, y));
                    }
                }
            }
        }
    }
    (kind, bbox, points)
}

/// 图层蒙版：用蒙版覆盖率乘以图层 alpha（蒙版缺失或已删除时保持原样）。
pub fn apply_layer_mask(
    state: &DocumentState,
    layer: &Layer,
    layer_buffer: &mut Buffer,
    stats: &mut RenderStats,
    store: &dyn BlobStore,
    masks: &crate::selection::MaskCache,
) {
    apply_layer_mask_warn(
        state,
        layer,
        layer_buffer,
        &mut stats.unsupported,
        store,
        masks,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_layer_mask_warn(
    state: &DocumentState,
    layer: &Layer,
    layer_buffer: &mut Buffer,
    warnings: &mut Vec<String>,
    store: &dyn BlobStore,
    masks: &crate::selection::MaskCache,
) {
    let Some(mask_id) = &layer.mask_id else {
        return;
    };
    let Some(mask) = state.masks.get(mask_id) else {
        warnings.push(format!("蒙版不存在: {mask_id}（图层 {}）", layer.id));
        return;
    };
    if mask.is_deleted() {
        return;
    }
    if !mask.patches.is_empty() {
        let load_blob = |s: &str| {
            s.parse::<yanshi_core::BlobHash>()
                .ok()
                .and_then(|hash| store.get(&hash).ok())
        };
        let compiled =
            masks.get_or_build(mask, state.width as i32, state.height as i32, &load_blob);
        compiled.apply_to_buffer(layer_buffer);
        return;
    }
    if matches!(
        mask.shape.get("kind").and_then(Value::as_str),
        Some("linear_gradient") | Some("radial_gradient") | Some("bitmap")
    ) {
        if mask.shape.get("kind").and_then(Value::as_str) == Some("bitmap") {
            let load_blob = |s: &str| {
                s.parse::<yanshi_core::BlobHash>()
                    .ok()
                    .and_then(|hash| store.get(&hash).ok())
            };
            let report =
                crate::selection::ensure_bitmap_masks_registered(&[&mask.shape], &load_blob);
            if !report.failed.is_empty() {
                warnings.push(format!(
                    "蒙版 {mask_id} 的位图无法读取或解码（本层不施加蒙版）: {:?}",
                    report.failed
                ));
                return;
            }
        }
        let shape = crate::selection::SelectionShape::from_selection(mask);
        shape.apply_mask_to_buffer(layer_buffer);
        return;
    }
    let coverage = if mask.shape.get("kind").and_then(Value::as_str) == Some("path") {
        match mask_path_coverage(state, &mask.shape, &layer_buffer.bbox()) {
            Ok(coverage) => coverage,
            Err(reason) => {
                warnings.push(format!(
                    "蒙版 {mask_id} 的 path 形状不可用：{reason}（本层不施加蒙版）"
                ));
                return;
            }
        }
    } else {
        coverage_from_shape_clipped(&mask.shape, &layer_buffer.bbox())
    };
    if mask.feather <= 0.0 && layer_buffer.step() == 1 {
        apply_coverage_mask_in_place(layer_buffer, &coverage, mask.invert);
        return;
    }
    let (origin_x, origin_y) = layer_buffer.origin();
    let mut mask_buffer = Buffer::new_stepped(
        origin_x,
        origin_y,
        layer_buffer.width(),
        layer_buffer.height(),
        layer_buffer.step(),
    );
    mask_buffer.fill_coverage(&coverage, [0.0, 0.0, 0.0, 1.0], BlendMode::Normal, 1.0);
    if mask.invert {
        for p in mask_buffer.pixels_mut().chunks_exact_mut(4) {
            p[0] = 0.0;
            p[1] = 0.0;
            p[2] = 0.0;
            p[3] = 1.0 - p[3];
        }
    }
    if mask.feather > 0.0 {
        let radius = (mask.feather / 2.0).round().max(1.0) as u32;
        crate::filter::box_blur(&mut mask_buffer, radius, 1);
    }
    layer_buffer.multiply_alpha_by(&mask_buffer);
}

pub(super) fn apply_coverage_mask_in_place(
    layer_buffer: &mut Buffer,
    coverage: &crate::geometry::Coverage,
    invert: bool,
) {
    let (origin_x, origin_y) = layer_buffer.origin();
    let dst_w = layer_buffer.width() as usize;
    let dst_h = layer_buffer.height() as usize;
    if dst_w == 0 || dst_h == 0 {
        return;
    }
    let doc_x0 = coverage.bbox.x as i64;
    let doc_y0 = coverage.bbox.y as i64;
    let cov_w = coverage.width as usize;
    let cov_h = coverage.height as i64;
    let start_x = (origin_x - doc_x0).max(0);
    let end_x = (origin_x + dst_w as i64 - doc_x0).min(coverage.width as i64);
    let overlap_x = (end_x - start_x).max(0) as usize;
    let local_x0 = if overlap_x > 0 {
        (doc_x0 + start_x - origin_x) as usize
    } else {
        0
    };
    let local_x1 = local_x0 + overlap_x;
    let sx0 = start_x as usize;
    let cov_data = coverage.data.as_slice();
    let row_len = dst_w * 4;

    crate::filter::for_each_f32_band_mut(
        dst_h,
        row_len,
        dst_w * dst_h,
        layer_buffer.pixels_mut(),
        |y0, rows, band| {
            for ry in 0..rows {
                let doc_y = origin_y + (y0 + ry) as i64;
                let cov_y = doc_y - doc_y0;
                let row = &mut band[ry * row_len..(ry + 1) * row_len];
                if cov_y < 0 || cov_y >= cov_h || overlap_x == 0 {
                    if !invert {
                        row.fill(0.0);
                    }
                    continue;
                }
                if local_x0 > 0 && !invert {
                    row[..local_x0 * 4].fill(0.0);
                }
                let cov_start = (cov_y as usize) * cov_w + sx0;
                crate::simd::multiply_alpha_f32_row(
                    &mut row[local_x0 * 4..local_x1 * 4],
                    &cov_data[cov_start..cov_start + overlap_x],
                    invert,
                );
                if local_x1 < dst_w && !invert {
                    row[local_x1 * 4..].fill(0.0);
                }
            }
        },
    );
}

/// 形状轮廓折线（闭合），用于描边。
pub fn shape_outline(kind: ShapeKind, bbox: Bbox, points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    match kind {
        ShapeKind::Rect => {
            let (x, y, w, h) = (bbox.x, bbox.y, bbox.w, bbox.h);
            vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
        }
        ShapeKind::Ellipse => {
            let cx = bbox.x + bbox.w / 2.0;
            let cy = bbox.y + bbox.h / 2.0;
            let rx = bbox.w / 2.0;
            let ry = bbox.h / 2.0;
            let segments = 48;
            (0..=segments)
                .map(|index| {
                    let angle = index as f64 / segments as f64 * std::f64::consts::TAU;
                    (cx + rx * libm::cos(angle), cy + ry * libm::sin(angle))
                })
                .collect()
        }
        ShapeKind::Polygon => {
            let mut outline = points.to_vec();
            if let Some(first) = points.first() {
                outline.push(*first);
            }
            outline
        }
        ShapeKind::Path => Vec::new(),
    }
}

/// 从区域缓冲区切出一个 tile（tile 内越出文档/缓冲区的部分保持透明）。
pub fn tile_from_buffer(buffer: &Buffer, grid: &TileGrid, key: TileKey) -> Tile {
    tile_from_buffer_preserving(buffer, grid, key, None)
}

/// 由缓冲生成 tile；`previous` 非空时，**缓冲未覆盖的像素沿用旧 tile**。
pub fn tile_from_buffer_preserving(
    buffer: &Buffer,
    grid: &TileGrid,
    key: TileKey,
    previous: Option<Tile>,
) -> Tile {
    let size = grid.tile_size();
    let bounds = grid.bounds(key);
    let origin_x = bounds.x as i64;
    let origin_y = bounds.y as i64;
    let (buffer_origin_x, buffer_origin_y) = buffer.origin();
    if previous.is_none()
        && buffer_origin_x == origin_x
        && buffer_origin_y == origin_y
        && buffer.width() == size
        && buffer.height() == size
        && origin_x + size as i64 <= grid.width() as i64
        && origin_y + size as i64 <= grid.height() as i64
    {
        if let Some(tile) = Tile::from_f32(key, size, buffer.pixels()) {
            return tile;
        }
    }
    let mut tile = match previous {
        Some(previous) if previous.size() == size => previous,
        _ => Tile::new(key, size),
    };
    let x_lo = (buffer_origin_x - origin_x).max(0);
    let x_hi = (size as i64)
        .min(grid.width() as i64 - origin_x)
        .min(buffer_origin_x + buffer.width() as i64 - origin_x);
    if x_hi > x_lo {
        let n = (x_hi - x_lo) as u32;
        let x0 = x_lo as u32;
        let src_x = (origin_x + x_lo - buffer_origin_x) as u32;
        for y in 0..size {
            let document_y = origin_y + y as i64;
            if document_y >= grid.height() as i64 {
                continue;
            }
            let buffer_y = document_y - buffer_origin_y;
            if buffer_y < 0 || buffer_y >= buffer.height() as i64 {
                continue;
            }
            let src = buffer.row_pixels(buffer_y as u32, src_x, n);
            tile.write_row_f32(y, x0, src);
        }
    }
    tile
}

/// 直通颜色 → 预乘（渲染器内部使用）。
pub fn premultiplied(color: LinearRgba) -> LinearRgba {
    premultiply(color)
}

pub(super) fn object_clip_from_selections(
    selections: &[(String, crate::selection::SelectionShape)],
    object: &yanshi_core::Object,
) -> Option<crate::selection::SelectionSet> {
    let mut clip = crate::selection::SelectionSet::new();
    let mut any = false;
    for (created_by, shape) in selections {
        if created_by.as_str() < object.created_by.as_str() {
            clip.push(shape.clone());
            any = true;
        }
    }
    any.then_some(clip)
}

/// 本图层相关的选区（含各自 `created_by`，用于判定"晚于选区创建"）✓。
pub fn object_clip(
    state: &DocumentState,
    layer_id: &str,
    object: &yanshi_core::Object,
) -> Option<crate::selection::SelectionSet> {
    if state.selections.is_empty() {
        return None;
    }
    let sels = layer_selections(state, layer_id);
    object_clip_from_selections(&sels, object)
}

/// 把选区覆盖度**逐像素**乘进形状覆盖率 ✓ —— 选区外一个像素都不会被写 ✓。
pub fn clip_coverage(
    coverage: &mut crate::geometry::Coverage,
    clip: &crate::selection::SelectionSet,
) {
    let w = coverage.width as usize;
    let h = coverage.height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let ox = coverage.bbox.x + 0.5;
    let oy = coverage.bbox.y + 0.5;
    crate::filter::for_each_f32_band_mut(h, w, w * h, &mut coverage.data, |y0, rows, band| {
        for ry in 0..rows {
            let document_y = oy + (y0 + ry) as f64;
            let row = &mut band[ry * w..(ry + 1) * w];
            for (x, slot) in row.iter_mut().enumerate() {
                if *slot == 0.0 {
                    continue;
                }
                *slot *= clip.coverage(ox + x as f64, document_y).clamp(0.0, 1.0);
            }
        }
    });
}

/// 本图层相关的选区（含 ，供判定先后）✓。
pub fn layer_selections(
    state: &DocumentState,
    layer_id: &str,
) -> Vec<(String, crate::selection::SelectionShape)> {
    let mut out = Vec::new();
    for selection in state.selections.values() {
        if selection.is_deleted() {
            continue;
        }
        if let Some(linked) = &selection.linked_layer {
            if linked != layer_id {
                continue;
            }
        }
        out.push((
            selection.created_by.clone(),
            crate::selection::SelectionShape::from_selection(selection),
        ));
    }
    out
}

/// **★ 只读位图探针 ✓ ★**（第 946 轮 ✓；**`YANSHI_BITMAP_PROBE=<文件>` ✓**）：
pub fn bitmap_probe(kind: &str, key: &str, width: u32, height: u32, bytes: &[u8]) {
    let Ok(path) = std::env::var("YANSHI_BITMAP_PROBE") else {
        return;
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(
            file,
            "BITMAP {kind} key={key} {width}x{height} len={} fnv={hash:016x}",
            bytes.len()
        );
    }
}

/// **★ 渲染但不量化 ✗ ★**（**第 486 轮 ✓；**目标第 6 条 ✓）
pub fn render_region_unquantized(
    renderer: &Renderer,
    state: &DocumentState,
    store: &dyn BlobStore,
    region: &Bbox,
    padding: u32,
    background: Option<[u8; 4]>,
    workers: usize,
) -> Result<(Buffer, RenderStats, RenderProbe, usize)> {
    let prepared = PreparedScene::build(renderer, state);
    parallel_impl::render_region(
        renderer, state, store, region, padding, padding, background, workers, 1, &prepared,
    )
}
