//! 试画缓冲（try_stroke / commit_stroke / discard_stroke / list_attempts）工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) struct AttemptRecord {
    pub(super) doc_id: String,
    pub(super) layer_id: String,
    pub(super) brush: String,
    pub(super) x0: i32,
    pub(super) y0: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgba: Vec<u8>,
    pub(super) painted: usize,
    pub(super) label: Option<String>,
    pub(super) status: &'static str,
    /// **原始参数**：`based_on` 靠它继承（第 602 轮：这个字段曾加失败，导致四次误判）。
    pub(super) params: Value,
    /// 创建序号（单调递增）⇒ 淘汰时按它取最旧的 ✓。
    pub(super) created: u64,
}

pub(super) type AttemptMap = std::collections::HashMap<String, AttemptRecord>;
static ATTEMPTS: std::sync::OnceLock<std::sync::Mutex<AttemptMap>> = std::sync::OnceLock::new();

pub(super) fn attempts() -> &'static std::sync::Mutex<AttemptMap> {
    ATTEMPTS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(super) const MAX_ATTEMPTS_PER_DOC: usize = 100;

pub(super) const MAX_ATTEMPT_LOG_LINES: usize = MAX_ATTEMPTS_PER_DOC * 4;

pub(super) const ATTEMPT_RETENTION_SECS: u64 = 7 * 24 * 60 * 60;

static ATTEMPT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn next_attempt_seq() -> u64 {
    ATTEMPT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn attempt_root() -> std::path::PathBuf {
    std::env::temp_dir().join("yanshi-attempts")
}

pub(super) fn evict_attempts_over_cap(
    map: &mut AttemptMap,
    doc_id: &str,
    cap: usize,
) -> Vec<String> {
    let mut mine: Vec<(u64, String)> = map
        .iter()
        .filter(|(_, record)| record.doc_id == doc_id)
        .map(|(id, record)| (record.created, id.clone()))
        .collect();
    if mine.len() <= cap {
        return Vec::new();
    }
    mine.sort_unstable();
    let overflow = mine.len() - cap;
    let mut evicted = Vec::with_capacity(overflow);
    for (_, id) in mine.into_iter().take(overflow) {
        map.remove(&id);
        evicted.push(id);
    }
    evicted
}

static ATTEMPT_CLEANUP: std::sync::Once = std::sync::Once::new();

pub(super) fn cleanup_stale_attempt_dirs() {
    ATTEMPT_CLEANUP.call_once(|| {
        let removed = cleanup_attempt_dirs_older_than(
            &attempt_root(),
            std::time::Duration::from_secs(ATTEMPT_RETENTION_SECS),
        );
        if removed > 0 {
            eprintln!("偃师：清理了 {removed} 个过期试画目录（超过 7 天）");
        }
    });
}

pub(super) fn cleanup_attempt_dirs_older_than(
    root: &std::path::Path,
    retention: std::time::Duration,
) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let newest = std::fs::read_dir(&path)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|file| file.metadata().ok()?.modified().ok())
            .max()
            .or_else(|| entry.metadata().ok().and_then(|meta| meta.modified().ok()));
        let stale = newest
            .and_then(|time| now.duration_since(time).ok())
            .is_some_and(|age| age > retention);
        if stale && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(super) fn prune_attempt_log(dir: &std::path::Path, max_lines: usize) {
    let path = dir.join("log.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return;
    }
    let kept = lines[lines.len() - max_lines..].join("\n");
    let _ = std::fs::write(&path, format!("{kept}\n"));
}

pub(super) fn write_try_batch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let label = optional_str(args, "label");
    let strokes = args
        .get("strokes")
        .and_then(Value::as_array)
        .ok_or_else(|| err_detail!(InvalidArgument, "strokes 必须是数组（每项一笔）"))?
        .clone();
    if strokes.is_empty() {
        return Err(err_detail!(InvalidArgument, "strokes 不能为空"));
    }
    let mut results: Vec<Value> = Vec::new();
    let mut attempt_ids: Vec<String> = Vec::new();
    let mut total_pixels = 0u64;
    for (index, stroke) in strokes.iter().enumerate() {
        if !stroke.is_object() {
            return Err(err_detail!(
                InvalidArgument,
                format!("strokes[{index}] 必须是 JSON 对象")
            ));
        }
        let mut single = stroke.clone();
        single["layer_id"] = json!(layer_id);
        if let Some(label) = label.as_ref() {
            single["label"] = json!(label);
        }
        single["want_image"] = json!(false);
        match write_try_stroke(ctx, &single) {
            Ok(value) => {
                if let Some(id) = value.get("attempt_id").and_then(Value::as_str) {
                    attempt_ids.push(id.to_owned());
                }
                total_pixels += value
                    .get("pixels_touched")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                results.push(value);
            }
            Err(error) => {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("第 {index} 笔试画失败：{error}")
                ))
            }
        }
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for r in &results {
        if let Some(bbox) = r.get("bbox").and_then(Value::as_array) {
            if bbox.len() == 4 {
                let v: Vec<f64> = bbox.iter().filter_map(Value::as_f64).collect();
                if v.len() == 4 {
                    min_x = min_x.min(v[0]);
                    min_y = min_y.min(v[1]);
                    max_x = max_x.max(v[0] + v[2]);
                    max_y = max_y.max(v[1] + v[3]);
                }
            }
        }
    }
    let merged_bbox = if min_x <= max_x && min_y <= max_y {
        json!([min_x, min_y, max_x - min_x, max_y - min_y])
    } else {
        Value::Null
    };
    Ok(json!({
        "ok": true,
        "attempt_ids": attempt_ids,
        "attempt_id": attempt_ids.first().cloned(),
        "count": results.len(),
        "per_stroke": results,
        "bbox": merged_bbox,
        "pixels_touched": total_pixels,
        "pixels_touched_total": total_pixels,
        "note": "逐笔试算、不落笔；顶层 bbox 是各笔的合并包围盒，pixels_touched 是合计；commit_batch(attempt_ids) 按同样顺序贴回",
    }))
}

pub(super) fn write_commit_batch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if let Some(single) = args.get("attempt_id").and_then(Value::as_str) {
        let value = write_commit_stroke(ctx, &json!({ "attempt_id": single }))?;
        return Ok(json!({
            "ok": true,
            "atom_ids": value.get("atom_id").cloned().into_iter().collect::<Vec<_>>(),
            "count": 1,
            "committed_as": "bitmap",
            "note": "按单数 attempt_id 提交；批量请传 attempt_ids 数组",
        }));
    }
    let ids: Vec<String> = match args.get("attempt_ids").and_then(Value::as_array) {
        Some(list) => {
            list.iter()
                .map(|value| {
                    value.as_str().map(str::to_owned).ok_or_else(|| {
                        err_detail!(InvalidArgument, "attempt_ids 里每一项都要是字符串")
                    })
                })
                .collect::<Result<Vec<_>>>()?
        }
        None => return Err(err_detail!(InvalidArgument, "attempt_ids 必须是数组")),
    };
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "attempt_ids 不能为空"));
    }
    let mut atom_ids: Vec<String> = Vec::new();
    for id in &ids {
        let single = json!({ "attempt_id": id });
        let value = write_commit_stroke(ctx, &single)?;
        if let Some(atom) = value.get("atom_id").and_then(Value::as_str) {
            atom_ids.push(atom.to_owned());
        }
    }
    Ok(json!({
        "ok": true,
        "atom_ids": atom_ids,
        "count": atom_ids.len(),
        "committed_as": "bitmap",
        "note": "按传入顺序贴回；atom_ids 可直接交给 revert_atoms 整组撤销",
    }))
}

pub(super) fn write_discard_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let attempt_id = require_str(args, "attempt_id")?;
    cleanup_stale_attempt_dirs();
    let mut map = attempts()
        .lock()
        .map_err(|_| err_detail!(PreconditionFailed, "尝试表锁失败"))?;
    let known: Vec<String> = map.keys().take(5).cloned().collect();
    let Some(record) = map.get_mut(&attempt_id) else {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("找不到尝试 {attempt_id} ⇒ 现有：{known:?}（先 try_stroke 再 discard_stroke）")
        ));
    };
    if record.status != "pending" {
        bail_invalid!(
            "尝试 {attempt_id} 已经是 {} ⇒ 只有 pending 的能丢弃",
            record.status
        );
    }
    record.status = "discarded";
    let meta = json!({
        "attempt_id": attempt_id,
        "doc_id": record.doc_id,
        "layer_id": record.layer_id,
        "brush": record.brush,
        "bbox": [record.x0, record.y0, record.x0 + record.width as i32, record.y0 + record.height as i32],
        "width": record.width,
        "height": record.height,
        "painted": record.painted,
        "label": record.label,
        "status": "discarded",
    });
    let dir = attempt_root().join(&ctx.doc_id);
    std::fs::create_dir_all(&dir).ok();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log.jsonl"))
    {
        use std::io::Write as _;
        let _ = writeln!(log, "{meta}");
    }
    Ok(json!({
        "ok": true,
        "attempt_id": attempt_id,
        "status": "discarded",
        "note": "已丢弃：文档没被改动，之后 commit_stroke 会拒绝这个编号",
    }))
}

pub(super) fn read_list_attempts(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?.unwrap_or(20).min(500) as usize;
    let want_label = optional_str(args, "label");
    let want_status = optional_str(args, "status");
    cleanup_stale_attempt_dirs();
    let dir = attempt_root().join(&ctx.doc_id);
    let text = std::fs::read_to_string(dir.join("log.jsonl")).unwrap_or_default();
    let mut hits: Vec<Value> = Vec::new();
    for line in text.lines().rev() {
        if hits.len() >= limit {
            break;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(label) = want_label.as_ref() {
            if entry.get("label").and_then(Value::as_str) != Some(label.as_str()) {
                continue;
            }
        }
        if let Some(status) = want_status.as_ref() {
            if entry.get("status").and_then(Value::as_str) != Some(status.as_str()) {
                continue;
            }
        }
        hits.push(entry);
    }
    Ok(json!({
        "attempts": hits,
        "count": hits.len(),
        "limit": limit,
        "dir": dir.display().to_string(),
        "note": "按写入顺序倒序（新的在前）；记录落在系统临时目录，跨进程重启仍在",
    }))
}

pub(super) fn write_commit_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let attempt_id = require_str(args, "attempt_id")?;
    let record = {
        let mut map = attempts()
            .lock()
            .map_err(|_| err_detail!(PreconditionFailed, "尝试表锁失败"))?;
        let known: Vec<String> = map.keys().take(5).cloned().collect();
        let Some(record) = map.get_mut(&attempt_id) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!(
                    "找不到尝试 {attempt_id} ⇒ 现有：{known:?}（先 try_stroke 再 commit_stroke）"
                )
            ));
        };
        if record.status != "pending" {
            bail_invalid!(
                "尝试 {attempt_id} 已经是 {} ⇒ 同一次只能提交一次",
                record.status
            );
        }
        record.status = "committed";
        AttemptRecord {
            doc_id: record.doc_id.clone(),
            layer_id: record.layer_id.clone(),
            brush: record.brush.clone(),
            x0: record.x0,
            y0: record.y0,
            width: record.width,
            height: record.height,
            rgba: record.rgba.clone(),
            painted: record.painted,
            label: record.label.clone(),
            status: "committed",
            params: record.params.clone(),
            created: record.created,
        }
    };
    if record.doc_id != ctx.doc_id {
        bail_invalid!(
            "尝试 {attempt_id} 属于文档 {}，当前文档是 {}",
            record.doc_id,
            ctx.doc_id
        );
    }
    let blob = ctx.workspace.store().put(&record.rgba)?;
    let import_args = json!({
        "layer_id": record.layer_id,
        "bitmap": {
            "blob_hash": blob,
            "size": record.rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {
            "x": record.x0 as f64,
            "y": record.y0 as f64,
            "w": record.width as f64,
            "h": record.height as f64,
        },
        "source": {"kind": "brush", "brush": record.brush},
    });
    ctx.pending_label = record.label.clone();
    let value = write_import_image(ctx, &import_args)?;
    Ok(json!({
        "ok": true,
        "attempt_id": attempt_id,
        "atom_id": value.get("atom_id").cloned().unwrap_or(Value::Null),
        "pixels_touched": record.painted,
        "committed_as": "bitmap",
        "note": "以位图贴回（方案 B）⇒ 与试画逐像素一致；撤销后重建不保证一致",
    }))
}

pub(super) fn write_try_stroke(ctx: &mut ToolContext<'_>, raw_args: &Value) -> Result<Value> {
    cleanup_stale_attempt_dirs();
    if optional_str(raw_args, "based_on").is_none() {
        for key in ["layer_id", "brush", "points"] {
            if raw_args.get(key).is_none() {
                bail_invalid!("缺少必填参数 {key}（或给 based_on 从上次继承）");
            }
        }
    }
    let mut merged_owned: Option<Value> = None;
    if let Some(base_id) = optional_str(raw_args, "based_on") {
        let base_params = {
            let map = attempts()
                .lock()
                .map_err(|_| err_detail!(PreconditionFailed, "尝试表锁失败"))?;
            match map.get(&base_id) {
                Some(record) => record.params.clone(),
                None => {
                    let known: Vec<String> = map.keys().take(5).cloned().collect();
                    return Err(err_detail!(ReferenceNotFound, format!("找不到 based_on 的尝试 {base_id} ⇒ 现有：{known:?}（先 try_stroke 再继承）")));
                }
            }
        };
        let mut base = base_params.as_object().cloned().unwrap_or_default();
        if let Some(over) = raw_args.as_object() {
            for (key, value) in over {
                if key == "based_on" {
                    continue;
                }
                base.insert(key.clone(), value.clone());
            }
        }
        merged_owned = Some(Value::Object(base));
    }
    let args: &Value = merged_owned.as_ref().unwrap_or(raw_args);
    let layer_id = require_str(args, "layer_id")?;
    let brush = require_str(args, "brush")?;
    let points = parse_brush_points(args)?;
    let size = args.get("size").and_then(Value::as_f64);
    let color = args.get("color");
    let opacity = args.get("opacity").and_then(Value::as_f64);
    let hardness = args.get("hardness").and_then(Value::as_f64);
    let want_image = args
        .get("want_image")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let margin = optional_count(args, "margin")?
        .unwrap_or(16)
        .min(i32::MAX as u64) as i64;
    let sensors = match args.get("sensors") {
        Some(value) if !value.is_null() => brush_sensors_from_value(value)?,
        _ => BrushSensors::default(),
    };
    let paint = paint_brush(
        ctx,
        &brush,
        &points,
        size,
        color,
        None,
        opacity,
        hardness,
        true,
        Some(&layer_id),
        None,
        yanshi_render::color::ColorMixing::Rgb,
        &[],
        None,
        sensors,
        parse_color_space_arg(args)?,
    )?;
    let bbox = [
        paint.x0,
        paint.y0,
        paint.x0 + paint.width as i32,
        paint.y0 + paint.height as i32,
    ];
    let attempt_dir = attempt_root().join(&ctx.doc_id);
    std::fs::create_dir_all(&attempt_dir).ok();
    let attempt_id = format!(
        "at{:x}{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
        std::process::id()
    );
    let evicted = {
        let label = optional_str(args, "label");
        let mut map = attempts()
            .lock()
            .map_err(|_| err_detail!(PreconditionFailed, "尝试表锁失败"))?;
        map.insert(
            attempt_id.clone(),
            AttemptRecord {
                doc_id: ctx.doc_id.clone(),
                layer_id: layer_id.clone(),
                brush: brush.clone(),
                x0: paint.x0,
                y0: paint.y0,
                width: paint.width,
                height: paint.height,
                rgba: paint.rgba.clone(),
                painted: paint.painted,
                label,
                status: "pending",
                params: args.clone(),
                created: next_attempt_seq(),
            },
        );
        evict_attempts_over_cap(&mut map, &ctx.doc_id, MAX_ATTEMPTS_PER_DOC)
    };
    if let Ok(map_guard) = attempts().lock() {
        if let Some(rec) = map_guard.get(&attempt_id) {
            let _ = std::fs::write(attempt_dir.join(format!("{attempt_id}.rgba")), &rec.rgba);
            let meta = json!({
                "attempt_id": attempt_id,
                "doc_id": rec.doc_id,
                "layer_id": rec.layer_id,
                "brush": rec.brush,
                "bbox": [rec.x0, rec.y0, rec.x0 + rec.width as i32, rec.y0 + rec.height as i32],
                "width": rec.width,
                "height": rec.height,
                "painted": rec.painted,
                "label": rec.label,
                "status": "pending",
            });
            let _ = std::fs::write(
                attempt_dir.join(format!("{attempt_id}.json")),
                meta.to_string(),
            );
            if let Ok(mut log) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(attempt_dir.join("log.jsonl"))
            {
                use std::io::Write as _;
                let _ = writeln!(log, "{meta}");
            }
        }
    }
    for id in &evicted {
        let _ = std::fs::remove_file(attempt_dir.join(format!("{id}.rgba")));
        let _ = std::fs::remove_file(attempt_dir.join(format!("{id}.json")));
    }
    prune_attempt_log(&attempt_dir, MAX_ATTEMPT_LOG_LINES);
    let evicted_count = evicted.len();
    let mut out = json!({
        "ok": true,
        "attempt_id": attempt_id,
        "bbox": bbox,
        "margin": margin,
        "pixels_touched": paint.painted,
        "dab_steps": paint.steps,
        "width": paint.width,
        "height": paint.height,
        "evicted_attempts": evicted,
        "evicted_count": evicted_count,
        "note": "试画不写入文档：没有原子、seq 不变、文件字节数不变",
    });
    if evicted_count > 0 {
        out["note"] = json!(format!(
            "试画不写入文档：没有原子、seq 不变、文件字节数不变；尝试表上限 {MAX_ATTEMPTS_PER_DOC} 条/文档 ⇒ 最旧的 {evicted_count} 条已淘汰（见 evicted_attempts）"
        ));
    }
    out["applied"] = applied_echo(ctx, args);
    let output_path = optional_str(args, "output_path");
    if want_image || output_path.is_some() {
        let (canvas_w, canvas_h) = {
            let doc = ctx.workspace.document_mut(&ctx.doc_id)?;
            (doc.state().width as i64, doc.state().height as i64)
        };
        let x0 = (paint.x0 as i64 - margin).max(0);
        let y0 = (paint.y0 as i64 - margin).max(0);
        let x1 = (paint.x0 as i64 + paint.width as i64 + margin).min(canvas_w);
        let y1 = (paint.y0 as i64 + paint.height as i64 + margin).min(canvas_h);
        let preview_w = (x1 - x0).max(0) as usize;
        let preview_h = (y1 - y0).max(0) as usize;
        let mut preview_rgba = vec![0u8; preview_w * preview_h * 4];
        let dx = (paint.x0 as i64 - x0) as usize;
        let dy = (paint.y0 as i64 - y0) as usize;
        for row in 0..paint.height {
            let source_start = row * paint.width * 4;
            let target_start = ((row + dy) * preview_w + dx) * 4;
            preview_rgba[target_start..target_start + paint.width * 4]
                .copy_from_slice(&paint.rgba[source_start..source_start + paint.width * 4]);
        }
        out["preview_bbox"] = json!([x0, y0, x1, y1]);
        out["preview_width"] = json!(preview_w);
        out["preview_height"] = json!(preview_h);
        if let Some(bytes) =
            yanshi_render::png::encode_png(preview_w as u32, preview_h as u32, &preview_rgba)
        {
            match &output_path {
                Some(raw_path) => {
                    let target = guarded_output_path(ctx, raw_path)?;
                    let overwritten = target.exists();
                    std::fs::write(&target, &bytes).map_err(|error| {
                        err_detail!(
                            InvalidArgument,
                            format!("写文件失败：{} ⇒ {error}", target.display())
                        )
                    })?;
                    out["image_file"] = json!({
                        "path": target.display().to_string(),
                        "bytes": bytes.len(),
                        "width": preview_w,
                        "height": preview_h,
                        "mime_type": "image/png",
                        "overwritten": overwritten,
                    });
                }
                None => {
                    out["image"] = json!(base64::encode(&bytes));
                }
            }
        }
    }
    Ok(out)
}
