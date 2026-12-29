//! 原子回滚、检查点、评论/建议列表与批量执行工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_revert_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let document = open_doc(ctx)?;
    let reverted: std::collections::HashSet<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.kind == AtomKind::Revert)
        .filter_map(|atom| {
            atom.payload
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let ids: Vec<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.group_id.as_deref() == Some(group_id.as_str()))
        .filter(|atom| !reverted.contains(&atom.id.to_string()))
        .map(|atom| atom.id.to_string())
        .collect();
    if ids.is_empty() {
        return Ok(json!({
            "ok": true,
            "group_id": group_id,
            "reverted_count": 0,
            "failed_count": 0,
            "note": "该组没有可撤销的原子（可能已撤过，或这个 group_id 从未用过）",
        }));
    }
    let inner = json!({ "atom_ids": ids });
    let mut out = write_revert_atoms(ctx, &inner)?;
    out["group_id"] = json!(group_id);
    Ok(out)
}

pub(super) fn write_revert_to_seq(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let target = optional_count(args, "seq")?
        .ok_or_else(|| err_detail!(InvalidArgument, "seq 必填（撤销 seq 大于它的笔迹）"))?;
    let document = open_doc(ctx)?;
    let reverted: std::collections::HashSet<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.kind == AtomKind::Revert)
        .filter_map(|atom| {
            atom.payload
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let ids: Vec<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| (atom.seq) > target)
        .filter(|atom| atom.payload.get("source").is_some())
        .filter(|atom| !reverted.contains(&atom.id.to_string()))
        .map(|atom| atom.id.to_string())
        .collect();
    if ids.is_empty() {
        return Ok(json!({
            "ok": true,
            "seq": target,
            "reverted_count": 0,
            "failed_count": 0,
            "note": "没有需要撤销的笔迹（seq 大于它的一笔都没有）",
        }));
    }
    let inner = json!({"atom_ids": ids});
    let mut out = write_revert_atoms(ctx, &inner)?;
    out["seq"] = json!(target);
    Ok(out)
}

pub(super) fn write_revert_atoms(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let ids: Vec<String> = match args.get("atom_ids").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    err_detail!(InvalidArgument, "atom_ids 里每一项都要是字符串（原子 id）")
                })
            })
            .collect::<Result<Vec<_>>>()?,
        None => {
            return Err(err_detail!(
                InvalidArgument,
                "atom_ids 必须是数组（原子 id 列表）"
            ))
        }
    };
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "atom_ids 不能为空"));
    }
    let mut reverted: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for id in ids {
        let single = json!({"atom_id": id});
        match write_history_atom(ctx, &single, AtomKind::Revert, "atom_id") {
            Ok(_) => reverted.push(id),
            Err(error) => failed.push(json!({"atom_id": id, "error": error.to_string()})),
        }
    }
    Ok(json!({
        "ok": failed.is_empty(),
        "reverted": reverted,
        "reverted_count": reverted.len(),
        "failed": failed,
        "failed_count": failed.len(),
        "note": "逐个撤销；有一条失败也照实报 failed，不假称全部成功",
    }))
}

pub(super) fn payload_str(atom: &yanshi_core::Atom, key: &str) -> Option<String> {
    if let Some(value) = atom.payload.get(key).and_then(Value::as_str) {
        return Some(value.to_owned());
    }
    atom.payload
        .get("source")
        .and_then(|source| source.get(key))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub(super) fn read_list_atoms(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document = open_doc(ctx)?;
    let limit = optional_count(args, "limit")?.unwrap_or(20).min(5000) as usize;
    let want_label = optional_str(args, "label");
    let want_layer = optional_str(args, "layer_id");
    let want_brush = optional_str(args, "brush").map(|value| value.to_lowercase());
    let since_seq = optional_count(args, "since_seq")?;
    let want_group = optional_str(args, "group_id");
    let want_thumb = args
        .get("want_thumb")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    const MAX_THUMBS: usize = 20;
    let thumb_size = {
        let asked = optional_count(args, "thumb_size")?.unwrap_or(0);
        u32::try_from(asked).map_err(|_| {
            err_detail!(
                InvalidArgument,
                format!(
                    "thumb_size 太大（{asked}）⇒ 缩略图边长上限 {}（不许回绕成 0）",
                    u32::MAX
                )
            )
        })?
    };
    let include_non_stroke = args
        .get("include_non_stroke")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let want_bbox = args
        .get("bbox")
        .and_then(Value::as_array)
        .and_then(|items| {
            if items.len() != 4 {
                return None;
            }
            let nums: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
            (nums.len() == 4).then(|| (nums[0], nums[1], nums[2], nums[3]))
        });

    let reverted: std::collections::HashSet<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.kind == AtomKind::Revert)
        .filter_map(|atom| {
            atom.payload
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let mut matched = 0usize;
    let mut hidden_non_stroke = 0usize;
    let mut hits: Vec<Value> = Vec::new();
    for atom in document.log().atoms().iter().rev() {
        if let Some(min) = since_seq {
            if (atom.seq) <= min {
                continue;
            }
        }
        if let Some(group) = want_group.as_ref() {
            if atom.group_id.as_ref() != Some(group) {
                continue;
            }
        }
        if let Some(label) = want_label.as_ref() {
            if atom.label.as_ref() != Some(label) {
                continue;
            }
        }
        if let Some(layer) = want_layer.as_ref() {
            if payload_str(atom, "layer_id").as_ref() != Some(layer) {
                continue;
            }
        }
        if reverted.contains(&atom.id.to_string()) {
            continue;
        }
        if let Some((bx, by, bw, bh)) = want_bbox {
            let region = atom.payload.get("region");
            let num = |key: &str| {
                region
                    .and_then(|value| value.get(key))
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::NAN)
            };
            let (rx, ry, rw, rh) = (num("x"), num("y"), num("w"), num("h"));
            if !rx.is_finite() || !ry.is_finite() || !rw.is_finite() || !rh.is_finite() {
                continue;
            }
            let apart = rx + rw < bx || bx + bw < rx || ry + rh < by || by + bh < ry;
            if apart {
                continue;
            }
        }
        if let Some(needle) = want_brush.as_ref() {
            let brush = payload_str(atom, "brush")
                .unwrap_or_default()
                .to_lowercase();
            if !brush.contains(needle.as_str()) {
                continue;
            }
        }
        if !include_non_stroke && atom.payload.get("source").is_none() {
            hidden_non_stroke += 1;
            continue;
        }
        matched += 1;
        if matched <= offset {
            continue;
        }
        if hits.len() > limit {
            continue;
        }
        let origin = payload_str(atom, "origin")
            .unwrap_or_else(|| origin_of(atom.kind, &atom.payload).to_owned());
        let origin = origin.as_str();
        hits.push(json!({
            "atom_id": atom.id.to_string(),
            "seq": atom.seq,
            "kind": kind_label(&atom.kind),
            "origin": origin,
            "stored_origin": payload_str(atom, "origin"),
            "label": atom.label,
            "group_id": atom.group_id,
            "layer_id": payload_str(atom, "layer_id"),
            "brush": payload_str(atom, "brush"),
            "timestamp": atom.timestamp,
            "region": atom.payload.get("region").cloned().unwrap_or(Value::Null),
        }));
    }
    let mut thumbs = 0usize;
    let mut skipped: Vec<String> = Vec::new();
    if want_thumb {
        for hit in hits.iter_mut() {
            let region = hit.get("region").cloned().unwrap_or(Value::Null);
            let num = |key: &str| region.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            let (rx, ry, rw, rh) = (num("x"), num("y"), num("w"), num("h"));
            let id = hit
                .get("atom_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if thumbs >= MAX_THUMBS || rw <= 0.0 || rh <= 0.0 || rw > 256.0 || rh > 256.0 {
                skipped.push(id);
                continue;
            }
            let bbox = yanshi_core::Bbox::new(rx, ry, rw, rh);
            let (w, h, pixels) = match ctx.workspace.render_region_raw(&ctx.doc_id, bbox) {
                Ok(rendered) => rendered,
                Err(error) => {
                    skipped.push(format!("{id}: 渲染失败: {error}"));
                    continue;
                }
            };
            if w > 0 && h > 0 {
                let (ew, eh, ebytes): (u32, u32, Vec<u8>) =
                    if thumb_size > 0 && (w > thumb_size || h > thumb_size) {
                        let (wu, hu) = (w as usize, h as usize);
                        let long = wu.max(hu);
                        let nw = (wu * thumb_size as usize / long).max(1);
                        let nh = (hu * thumb_size as usize / long).max(1);
                        let mut small = vec![0u8; nw * nh * 4];
                        for yy in 0..nh {
                            let sy = (yy * hu / nh).min(hu - 1);
                            for xx in 0..nw {
                                let sx = (xx * wu / nw).min(wu - 1);
                                let si = (sy * wu + sx) * 4;
                                let di = (yy * nw + xx) * 4;
                                small[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
                            }
                        }
                        (nw as u32, nh as u32, small)
                    } else {
                        (w, h, pixels.clone())
                    };
                if let Some(png) = yanshi_render::png::encode_png(ew, eh, &ebytes) {
                    hit["thumbnail"] = json!(base64::encode(&png));
                    thumbs += 1;
                }
            }
        }
    }
    let has_more = limit > 0 && hits.len() > limit;
    hits.truncate(limit);
    let truncated = has_more;
    Ok(json!({
        "atoms": hits,
        "count": hits.len(),
        "total": matched,
        "hidden_non_stroke": hidden_non_stroke,
        "offset": offset,
        "truncated": truncated,
        "has_more": truncated,
        "limit": limit,
        "thumbnail_count": thumbs,
        "thumbnail_skipped": skipped,
        "note": "按 seq 倒序（新的在前）；用 `offset` 翻页，`truncated`/`has_more` 为真表示满页；\
                 **`kind` 是存储形态**（笔触在库里也是 `import_image`）⇒ 判来源请看 `origin`（drawn/imported/generated/system）",
    }))
}

pub(super) fn read_get_atom(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let atom_id = require_str(args, "atom_id")?;
    let document = open_doc(ctx)?;
    let atom = document
        .log()
        .get(&atom_id)
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("原子 {atom_id} 不在日志里")))?;
    Ok(json!({
        "atom_id": atom.id.to_string(),
        "seq": atom.seq,
        "kind": kind_label(&atom.kind),
        "actor": atom.actor.to_string(),
        "session": atom.session.to_string(),
        "timestamp": atom.timestamp,
        "message": atom.message,
        "label": atom.label,
        "changeset_id": atom.changeset_id.as_ref().map(|id| id.to_string()),
        "parents": atom.parents.iter().map(|id| id.to_string()).collect::<Vec<_>>(),
        "payload": atom.payload,
    }))
}

pub(super) fn read_list_comments(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let limit = optional_count(args, "limit")?.unwrap_or(50).clamp(1, 500) as usize;
    let actor = optional_str(args, "actor");
    let object_id = optional_str(args, "object_id");
    let document = open_doc(ctx)?;
    let mut comments = Vec::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Comment {
            continue;
        }
        let seq = atom.seq;
        if seq <= since {
            continue;
        }
        let actor_id = atom.actor.to_string();
        if let Some(wanted) = &actor {
            if &actor_id != wanted {
                continue;
            }
        }
        let payload = &atom.payload;
        let target_object = payload
            .get("object_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(wanted) = &object_id {
            if target_object.as_deref() != Some(wanted.as_str()) {
                continue;
            }
        }
        comments.push(json!({
            "atom_id": atom.id.to_string(),
            "seq": seq,
            "actor": actor_id,
            "session": atom.session.to_string(),
            "text": payload.get("text").and_then(Value::as_str).unwrap_or_default(),
            "target_atom": payload.get("target_atom").and_then(Value::as_str),
            "object_id": target_object,
            "timestamp": atom.timestamp,
        }));
    }
    let count = comments.len();
    let truncated = count > limit;
    comments.truncate(limit);
    let returned = comments.len();
    let next_since = comments
        .last()
        .and_then(|item| item.get("seq"))
        .and_then(Value::as_u64)
        .unwrap_or(since);
    comments.reverse();
    Ok(json!({
        "comments": comments,
        "count": count,
        "returned": returned,
        "truncated": truncated,
        "limit": limit,
        "next_since": next_since,
    }))
}

pub(super) fn read_list_suggestions(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let filter = optional_str(args, "status");
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let limit = optional_count(args, "limit")?.unwrap_or(50).clamp(1, 500) as usize;
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let document = open_doc(ctx)?;
    let log = document.log();
    let mut accepted: BTreeSet<String> = BTreeSet::new();
    let mut rejected: BTreeMap<String, String> = BTreeMap::new();
    for atom in log.iter() {
        match atom.kind {
            AtomKind::AcceptSuggestion => {
                if let Some(target) = atom.payload.get("target_atom_id").and_then(Value::as_str) {
                    accepted.insert(target.to_owned());
                }
            }
            AtomKind::RejectSuggestion => {
                if let Some(target) = atom.payload.get("target_atom_id").and_then(Value::as_str) {
                    let reason = atom
                        .payload
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    rejected.insert(target.to_owned(), reason);
                }
            }
            _ => {}
        }
    }
    let mut suggestions = Vec::new();
    for atom in log.iter() {
        if atom.kind != AtomKind::Suggest || atom.seq <= since {
            continue;
        }
        let status = if accepted.contains(&atom.id) {
            "accepted"
        } else if rejected.contains_key(&atom.id) {
            "rejected"
        } else {
            "pending"
        };
        if let Some(filter) = filter.as_deref() {
            if filter != status {
                continue;
            }
        }
        suggestions.push(json!({
            "suggestion_id": atom.id,
            "seq": atom.seq,
            "actor": atom.actor,
            "annotation_id": atom.payload.get("annotation_id").cloned().unwrap_or(Value::Null),
            "summary": atom.payload.get("summary").cloned().unwrap_or(Value::Null),
            "priority": atom.payload.get("priority").cloned().unwrap_or(json!(5)),
            "patch": atom.payload.get("patch").cloned().unwrap_or(Value::Null),
            "status": status,
            "reason": rejected.get(&atom.id).cloned().unwrap_or_default(),
        }));
    }
    suggestions.sort_by(|left, right| {
        let left_priority = left["priority"].as_i64().unwrap_or(5);
        let right_priority = right["priority"].as_i64().unwrap_or(5);
        right_priority.cmp(&left_priority).then(
            left["seq"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&right["seq"].as_u64().unwrap_or(0)),
        )
    });
    let total = suggestions.len();
    let pending = suggestions
        .iter()
        .filter(|suggestion| suggestion["status"] == json!("pending"))
        .count();
    let pending_patches: Vec<(String, SuggestScope)> = suggestions
        .iter()
        .filter(|suggestion| suggestion["status"] == json!("pending"))
        .filter_map(|suggestion| {
            let id = suggestion["suggestion_id"].as_str()?.to_owned();
            let patch = suggestion["patch"].as_array()?;
            Some((id, suggestion_scope(patch)))
        })
        .collect();
    let mut conflicts = Vec::new();
    for (index, (left_id, left)) in pending_patches.iter().enumerate() {
        for (right_id, right) in pending_patches.iter().skip(index + 1) {
            if let Some(reason) = scopes_conflict(left, right) {
                conflicts.push(json!({
                    "suggestion_id": left_id,
                    "conflicts_with": right_id,
                    "reason": reason,
                }));
            }
        }
    }

    let page: Vec<Value> = suggestions.into_iter().skip(offset).take(limit).collect();
    Ok(json!({
        "suggestions": page,
        "conflicts": conflicts,
        "pending": pending,
        "total": total,
        "offset": offset,
        "limit": limit,
        "since_seq": since,
    }))
}

pub(super) fn write_comment(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let text = require_str(args, "text")?;
    let mut payload = json!({ "text": text });
    if let Some(target) = optional_str(args, "target_atom") {
        payload["target_atom"] = json!(target);
    }
    if let Some(object_id) = optional_str(args, "object_id") {
        payload["object_id"] = json!(object_id);
    }
    let result = ctx.commit(AtomKind::Comment, payload)?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn write_checkpoint(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = optional_str(args, "name")
        .unwrap_or_else(|| format!("ckpt_{}", yanshi_core::Ulid::new().encode()));
    let checkpoint_id = format!("ckpt_{}", yanshi_core::Ulid::new().encode());
    let anchor_seq = {
        let document = open_doc(ctx)?;
        document.head_seq()
    };
    let mut payload = json!({
        "checkpoint_id": checkpoint_id,
        "name": name,
        "anchor_seq": anchor_seq,
    });
    if let Some(message) = optional_str(args, "message") {
        payload["message"] = json!(message);
    }
    let result = ctx.commit(AtomKind::CreateCheckpoint, payload)?;
    let snapshot = ctx
        .workspace
        .document_mut(&ctx.doc_id)?
        .snapshot_now(ctx.now)
        .ok();
    let mut response = finish_mutation(ctx, &result, None)?;
    response["checkpoint_id"] = json!(checkpoint_id);
    response["snapshot_id"] = json!(snapshot);
    Ok(response)
}

pub(super) fn write_declare_head(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let base_type = require_str(args, "base_type")?;
    let base_id = require_str(args, "base_id")?;
    let base = match base_type.as_str() {
        "atom" | "declare_head" => HeadBase::Atom(base_id.clone()),
        "checkpoint" => HeadBase::Checkpoint(base_id.clone()),
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!("base_type 必须是 atom 或 checkpoint，得到 {other}")
            ))
        }
    };
    let reason = optional_str(args, "reason");
    let atom = ctx
        .workspace
        .document(&ctx.doc_id)
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id)))?
        .declare_head_atom(&ctx.actor, &ctx.session, base, reason.as_deref());
    let result = ctx
        .workspace
        .commit(&ctx.doc_id, atom, &ctx.actor, ctx.owner)?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn write_revert_to(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let atom_id = require_str(args, "atom_id")?;
    let result = ctx.commit(
        AtomKind::DeclareHead,
        json!({"base": {"type": "atom", "id": atom_id}, "reason": "revert_to"}),
    )?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn write_restore_checkpoint(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let checkpoint_id = require_str(args, "checkpoint_id")?;
    let result = ctx.commit(
        AtomKind::DeclareHead,
        json!({"base": {"type": "checkpoint", "id": checkpoint_id}, "reason": "restore_checkpoint"}),
    )?;
    finish_mutation(ctx, &result, None)
}

pub(super) const BATCH_MAX_CALLS: usize = 500;
pub(super) const BATCH_SEGMENT_CALLS: usize = 100;

pub(super) const BATCH_RSS_LIMIT_DEFAULT_MB: u64 = 4 * 1024;

pub(super) fn parse_batch_rss_limit_mb(text: Option<&str>) -> u64 {
    text.and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|limit| *limit >= 1)
        .unwrap_or(BATCH_RSS_LIMIT_DEFAULT_MB)
}

pub(super) fn batch_rss_limit_mb() -> u64 {
    parse_batch_rss_limit_mb(std::env::var("YANSHI_BATCH_RSS_LIMIT_MB").ok().as_deref())
}

pub(super) fn batch_memory_limits_json() -> Value {
    json!({
        "batch_rss_limit_mb": batch_rss_limit_mb(),
        "doc_memory_budget_mb": Workspace::memory_budget_bytes() / (1_024 * 1_024),
    })
}

pub(super) fn batch_memory_pressure_level(rss_mb: Option<u64>, rss_limit_mb: u64) -> &'static str {
    let Some(rss) = rss_mb else {
        return "unknown";
    };
    if rss_limit_mb == 0 {
        return "critical";
    }
    let ratio_x100 = rss as u128 * 100 / rss_limit_mb as u128;
    if ratio_x100 >= 100 {
        "critical"
    } else if ratio_x100 >= 75 {
        "high"
    } else if ratio_x100 >= 50 {
        "moderate"
    } else {
        "low"
    }
}

pub(super) fn attach_batch_memory_signal(response: &mut Value) {
    let limit = batch_rss_limit_mb();
    let rss = proc_rss_mb();
    response["server_rss_mb"] = json!(rss);
    response["memory_pressure"] = json!(batch_memory_pressure_level(rss, limit));
}

pub(super) fn batch_watermark_reason() -> Option<String> {
    batch_watermark_reason_for(proc_rss_mb(), proc_mem_available_mb())
}

pub(super) fn batch_watermark_reason_for(
    rss_mb: Option<u64>,
    mem_available_mb: Option<u64>,
) -> Option<String> {
    batch_watermark_reason_for_limit(rss_mb, mem_available_mb, batch_rss_limit_mb())
}

pub(super) fn batch_watermark_reason_for_limit(
    rss_mb: Option<u64>,
    mem_available_mb: Option<u64>,
    rss_limit_mb: u64,
) -> Option<String> {
    const MEM_AVAILABLE_FLOOR_MB: u64 = 512;
    if let Some(rss) = rss_mb {
        if rss > rss_limit_mb {
            return Some(format!(
                "进程 RSS {rss}MB 超过 {rss_limit_mb}MB 上限 ⇒ 提前停止，不再开始新子调用（已提交的保留）"
            ));
        }
    }
    if let Some(available) = mem_available_mb {
        if available < MEM_AVAILABLE_FLOOR_MB {
            return Some(format!(
                "系统可用内存 {available}MB 低于 {MEM_AVAILABLE_FLOOR_MB}MB 下限 ⇒ 提前停止，不再开始新子调用（已提交的保留）"
            ));
        }
    }
    None
}

pub(super) fn batch_stroke_evidence(
    index: usize,
    name: &str,
    value: &Value,
    failed: bool,
) -> Value {
    if failed {
        return json!({
            "index": index,
            "tool": name,
            "ok": false,
            "error": value.clone(),
        });
    }
    let Some(_) = value.get("painted_pixels").and_then(Value::as_u64) else {
        return json!({"index": index, "tool": name, "ok": true});
    };
    let clipped = value
        .get("painted_pixels_clipped")
        .and_then(Value::as_u64)
        .or_else(|| value.get("painted_pixels").and_then(Value::as_u64));
    let delta = value
        .get("max_channel_delta")
        .and_then(Value::as_u64)
        .or_else(|| value.get("paint_delta").and_then(Value::as_u64));
    json!({
        "index": index,
        "tool": name,
        "ok": true,
        "landed": value.get("landed").cloned().unwrap_or(Value::Null),
        "painted_pixels_clipped": clipped.map(Value::from).unwrap_or(Value::Null),
        "ink_mass": value.get("ink_mass").cloned().unwrap_or(Value::Null),
        "max_channel_delta": delta.map(Value::from).unwrap_or(Value::Null),
    })
}

pub(super) fn batch_validate_only(
    ctx: &ToolContext<'_>,
    registry: &ToolRegistry,
    calls: &[Value],
) -> Value {
    let mut failed_calls: Vec<Value> = Vec::new();
    let mut validated_calls: Vec<Value> = Vec::new();
    for (call_index, call) in calls.iter().enumerate() {
        let name = call
            .get("tool")
            .or_else(|| call.get("name"))
            .and_then(Value::as_str);
        let Some(name) = name else {
            failed_calls.push(json!({
                "index": call_index,
                "name": Value::Null,
                "error": error_response(&err_detail!(InvalidArgument, "batch 子调用缺少 tool/name（validate_only 校验失败）")),
            }));
            validated_calls.push(json!({"index": call_index, "tool": Value::Null, "ok": false}));
            continue;
        };
        let arguments = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let failure: Option<YanshiError> = if name == "batch" {
            Some(err_detail!(InvalidArgument, "batch 不允许嵌套"))
        } else {
            match registry.get(name) {
                None => Some(err_detail!(
                    InvalidArgument,
                    format!("batch 中的工具 {name} 不存在")
                )),
                Some(spec) => validate_args(spec, &arguments).err(),
            }
        };
        match failure {
            Some(error) => {
                failed_calls.push(json!({
                    "index": call_index,
                    "name": name,
                    "error": error_response(&error),
                }));
                validated_calls.push(json!({"index": call_index, "tool": name, "ok": false}));
            }
            None => {
                validated_calls.push(json!({"index": call_index, "tool": name, "ok": true}));
            }
        }
    }
    let fail_count = failed_calls.len();
    let total = calls.len();
    let head = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    let mut response = json!({
        "ok": fail_count == 0,
        "validate_only": true,
        "validated": fail_count == 0,
        "executed": false,
        "failed_calls": failed_calls,
        "validated_calls": validated_calls,
        "ok_count": total - fail_count,
        "fail_count": fail_count,
        "all_ok": fail_count == 0,
        "count": total,
        "atom_ids": [],
        "changeset_id": Value::Null,
        "head": head,
    });
    if fail_count > 0 {
        response["error"] = json!(format!(
            "validate_only：{fail_count}/{total} 个子调用校验失败，见 failed_calls（未执行、零原子落下）"
        ));
    }
    response
}

fn make_failed_call_entry(index: usize, name: &str, rendered: Value) -> Value {
    let error_code = rendered
        .get("error_code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let detail = rendered
        .get("context")
        .and_then(|c| c.get("detail"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let reason = if detail.is_empty() {
        error_code.clone()
    } else {
        detail
    };
    serde_json::json!({
        "index": index,
        "name": name,
        "error_code": error_code,
        "reason": reason,
        "error": rendered,
    })
}

fn build_failure_summary(failed_calls: &[Value]) -> Value {
    let Some(first) = failed_calls.first() else {
        return Value::Null;
    };
    let code = first
        .get("error_code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let reason = first
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or(&code)
        .to_owned();
    json!({
        "fail_count": failed_calls.len(),
        "first_index": first.get("index").cloned().unwrap_or(Value::Null),
        "first_tool": first.get("name").cloned().unwrap_or(Value::Null),
        "first_error_code": code,
        "first_error": reason,
    })
}

/// BUG-05: Classify error message into a stable template category so varying brush sizes
/// or coordinates do not explode `failed_reasons` into dozens of near-identical entries.
fn classify_failure_category(error_code: &str, reason: &str) -> (&'static str, &'static str) {
    if reason.contains("涂抹类") || reason.contains("还没有颜色") {
        (
            "smudge_empty_canvas",
            "涂抹笔刷需在已有颜料区域使用，或在空白图层降级为纯上色（smudge=0）",
        )
    } else if reason.contains("没落下任何像素")
        || reason.contains("dab")
        || reason.contains("路径") && reason.contains("短")
    {
        (
            "dab_spacing_underflow",
            "路径弧长短于笔刷 dab 间距；可加长路径、减小 size、增大 dabs_per_actual_radius 或传 min_dab_guarantee: true",
        )
    } else if error_code == "resource_exhausted"
        || reason.contains("CAS")
        || reason.contains("磁盘")
    {
        (
            "cas_io_exhausted",
            "磁盘或 CAS 空间不足；请调大 flush_every（4K 建议 >= 2000）并开启 compact_intermediate: true",
        )
    } else if reason.contains("opacity") && reason.contains("0") {
        ("zero_opacity", "有效透明度为 0，请增大 opacity 或 color.a")
    } else if error_code == "invalid_argument" {
        (
            "invalid_argument",
            "参数校验失败，请检查坐标、压感或字段类型",
        )
    } else if error_code == "precondition_failed" {
        (
            "precondition_failed",
            "前置条件不满足，请检查图层、笔刷或画布状态",
        )
    } else {
        ("other", "调用失败，请结合 sample_indices 检查原始入参")
    }
}

fn build_failed_reasons(failed_calls: &[Value]) -> Value {
    if failed_calls.is_empty() {
        return json!([]);
    }
    struct Bucket {
        count: usize,
        size_min: Option<f64>,
        size_max: Option<f64>,
        indices: Vec<usize>,
        hint: &'static str,
        sample_reason: String,
    }
    let mut grouped: std::collections::BTreeMap<(String, String, String), Bucket> =
        std::collections::BTreeMap::new();
    for entry in failed_calls {
        let ec = entry
            .get("error_code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let rs = entry
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or(&ec)
            .to_owned();
        let brush = entry
            .get("brush")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let size = entry.get("size").and_then(Value::as_f64);
        let idx = entry.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let (category, hint) = classify_failure_category(&ec, &rs);
        let bucket = grouped
            .entry((ec, brush, category.to_owned()))
            .or_insert_with(|| {
                let short_reason: String = rs.chars().take(120).collect();
                Bucket {
                    count: 0,
                    size_min: None,
                    size_max: None,
                    indices: Vec::new(),
                    hint,
                    sample_reason: short_reason,
                }
            });
        bucket.count += 1;
        if let Some(sz) = size {
            bucket.size_min = Some(bucket.size_min.map_or(sz, |m| m.min(sz)));
            bucket.size_max = Some(bucket.size_max.map_or(sz, |m| m.max(sz)));
        }
        if bucket.indices.len() < 10 {
            bucket.indices.push(idx);
        }
    }
    let mut entries: Vec<_> = grouped.into_iter().collect();
    entries.sort_by_key(|a| std::cmp::Reverse(a.1.count));

    // Cap serialized output to <= 2048 bytes to protect MCP / LLM context windows.
    const MAX_JSON_BYTES: usize = 2048;
    let mut by_reason: Vec<Value> = Vec::new();
    let mut total_bytes = 2usize; // "[]"
    let mut omitted_groups = 0usize;
    for ((ec, brush, category), b) in entries {
        let mut obj = json!({
            "error_code": ec,
            "category": category,
            "reason": b.sample_reason,
            "count": b.count,
            "indices": b.indices,
            "sample_indices": b.indices,
            "hint": b.hint,
        });
        if !brush.is_empty() {
            obj["brush"] = json!(brush);
        }
        if let (Some(lo), Some(hi)) = (b.size_min, b.size_max) {
            obj["size_range"] = json!([(lo * 10.0).round() / 10.0, (hi * 10.0).round() / 10.0]);
        }
        let encoded_len = serde_json::to_string(&obj).map(|s| s.len()).unwrap_or(256);
        if !by_reason.is_empty() && total_bytes + encoded_len + 80 > MAX_JSON_BYTES {
            omitted_groups += 1;
            continue;
        }
        total_bytes += encoded_len + 1;
        by_reason.push(obj);
    }
    if omitted_groups > 0 {
        by_reason.push(json!({
            "category": "truncated",
            "omitted_groups": omitted_groups,
            "hint": "已按 2KB 上限截断剩余低频错误分组",
        }));
    }
    json!(by_reason)
}

pub(super) fn write_batch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let calls = require_object(args, "calls")?;
    let calls = calls.as_array().ok_or_else(|| missing("calls"))?;
    if calls.is_empty() {
        return Err(err_detail!(InvalidArgument, "batch 至少需要一个调用"));
    }
    if calls.len() > BATCH_MAX_CALLS {
        bail_invalid!(
            "batch 一次最多 {BATCH_MAX_CALLS} 个调用，得到 {} ⇒ 拆成多个 batch 再调",
            calls.len()
        );
    }
    for (call_index, call) in calls.iter().enumerate() {
        let sub_doc_id = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .and_then(|arguments| arguments.get("doc_id"))
            .and_then(Value::as_str);
        if let Some(sub_doc_id) = sub_doc_id {
            if sub_doc_id != ctx.doc_id {
                bail_invalid!("batch 第 {call_index} 个子调用的 doc_id 是 {sub_doc_id}，与本批 doc_id {} 不一致 ⇒ 整批拒绝（一个 batch 只写一个文档；请把子调用拆到与本批 doc_id 相同的 batch 里）", ctx.doc_id);
            }
        }
    }
    let registry = match &ctx.active_profiles {
        Some(profiles) => ToolRegistry::with_profiles(profiles),
        None => ToolRegistry::full(),
    };
    let atomic = optional_bool(args, "atomic").unwrap_or(false);
    if optional_bool(args, "validate_only").unwrap_or(false) {
        return Ok(batch_validate_only(ctx, &registry, calls));
    }
    let changeset = Changeset::new_id();
    let previous_silent = ctx.silent;
    if optional_bool(args, "silent").unwrap_or(true) {
        ctx.silent = true;
    }
    let batch_wait = optional_bool(args, "wait_for_render");
    let previous_wait = ctx.wait_for_render;
    if let Some(wait) = batch_wait {
        ctx.set_wait_for_render(wait);
    }
    let previous_preview = ctx.preview;
    let previous_message = std::mem::replace(&mut ctx.batch_message, optional_str(args, "message"));
    let slim_receipt = optional_bool(args, "slim_receipt").unwrap_or(false);
    let preview_every = optional_count(args, "preview_every_n_strokes")?.unwrap_or(0);
    let preview_interval_ms = optional_count(args, "preview_interval_ms")?.unwrap_or(0);
    let mut last_preview = std::time::Instant::now();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut results = Vec::new();
    let mut atom_ids = Vec::new();
    let mut cancelled: Option<YanshiError> = None;
    let mut failed_calls: Vec<Value> = Vec::new();
    let mut stopped_early: Option<String> = None;

    let mut stroke_evidence: Vec<Value> = Vec::new();
    let mut painted_total: u64 = 0;
    let mut painted_clipped_total: u64 = 0;
    let mut stroke_calls: u64 = 0;
    for (call_index, call) in calls.iter().enumerate() {
        if let Err(error) = ctx.check_cancelled() {
            cancelled = Some(error);
            break;
        }
        if call_index % BATCH_SEGMENT_CALLS == 0 {
            if let Some(reason) = batch_watermark_reason() {
                stopped_early = Some(reason);
                break;
            }
        }
        let due_by_count = preview_every > 0 && (call_index as u64 + 1) % preview_every == 0;
        let due_by_time = preview_interval_ms > 0
            && last_preview.elapsed().as_millis() as u64 >= preview_interval_ms;
        let want_preview = due_by_count || due_by_time;
        let saved_silent = ctx.silent;
        if want_preview {
            ctx.silent = false;
        }
        let saved_wait = ctx.wait_for_render;
        let saved_preview = ctx.preview;
        let name = resolve_tool_alias(
            call.get("tool")
                .or_else(|| call.get("name"))
                .and_then(Value::as_str)
                .ok_or_else(|| missing("calls[].tool"))?,
        );
        if name == "batch" {
            ctx.changeset = previous;
            ctx.batch_message = previous_message;
            ctx.set_wait_for_render(previous_wait);
            ctx.preview = previous_preview;
            return Err(err_detail!(InvalidArgument, "batch 不允许嵌套"));
        }
        let arguments = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let failed_before = failed_calls.len();
        let value = match registry.get(name) {
            Some(spec) => match validate_args(spec, &arguments) {
                Err(error) => {
                    let error = if name == "brush_stroke" {
                        missing_layer_id_with_layers(ctx, error)
                    } else {
                        error
                    };
                    let rendered = error_response(&error);
                    failed_calls.push(make_failed_call_entry(call_index, name, rendered.clone()));
                    rendered
                }
                Ok(()) => match dispatch(spec, ctx, &arguments) {
                    Ok(value) => ok_response(value),
                    Err(error) => {
                        let rendered = error_response(&error);
                        failed_calls.push(make_failed_call_entry(
                            call_index,
                            name,
                            rendered.clone(),
                        ));
                        rendered
                    }
                },
            },
            None => {
                let rendered = error_response(&err_detail!(
                    InvalidArgument,
                    format!("batch 中的工具 {name} 不存在")
                ));
                failed_calls.push(make_failed_call_entry(call_index, name, rendered.clone()));
                rendered
            }
        };
        if let Some(wait) = batch_wait {
            ctx.set_wait_for_render(wait);
        } else {
            ctx.set_wait_for_render(saved_wait);
        }
        ctx.preview = saved_preview;
        if let Some(atom_id) = value.get("atom_id").and_then(Value::as_str) {
            atom_ids.push(json!(atom_id));
        }
        if let Some(painted) = value.get("painted_pixels").and_then(Value::as_u64) {
            painted_total += painted;
            stroke_calls += 1;
            painted_clipped_total += value
                .get("painted_pixels_clipped")
                .and_then(Value::as_u64)
                .unwrap_or(painted);
        }
        stroke_evidence.push(batch_stroke_evidence(
            call_index,
            name,
            &value,
            failed_calls.len() > failed_before,
        ));
        results.push(json!({"tool": name, "result": value}));
        if want_preview {
            last_preview = std::time::Instant::now();
            if due_by_time {
                let size = ctx
                    .workspace
                    .document(&ctx.doc_id)
                    .map(|document| (document.state().width, document.state().height));
                if let Some((width, height)) = size {
                    if width > 0 && height > 0 {
                        let bbox = yanshi_core::Bbox::new(0.0, 0.0, width as f64, height as f64);
                        if let Ok((_, _, pixels)) =
                            ctx.workspace.render_region_raw(&ctx.doc_id, bbox)
                        {
                            if let Some(png) =
                                yanshi_render::png::encode_png(width, height, &pixels)
                            {
                                let _ = ctx.workspace.cache_full_frame_png(&ctx.doc_id, &png);
                            }
                        }
                    }
                }
            }
        }
        ctx.silent = saved_silent;
    }
    ctx.changeset = previous;
    ctx.silent = previous_silent;
    ctx.set_wait_for_render(previous_wait);
    ctx.preview = previous_preview;
    if let Some(error) = cancelled {
        let outcome = revert_changeset_atoms(ctx, &changeset);
        let (reverted, ok) = match outcome {
            Ok((count, _)) => (count, true),
            Err(_) => (0, false),
        };
        let mut response = error_response(&error);
        response["rolled_back"] = json!({
            "changeset_id": changeset,
            "reverted": reverted,
            "ok": ok,
            "completed_calls": results.len(),
            "total_calls": calls.len(),
        });
        response["execution"] = execution_report(ctx);
        attach_batch_memory_signal(&mut response);
        return Ok(response);
    }
    let head = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    if let Some(reason) = stopped_early {
        let mut response = error_response(&err_detail!(ResourceExhausted, reason));
        response["stopped_early"] = json!(true);
        response["memory_limits"] = batch_memory_limits_json();
        attach_batch_memory_signal(&mut response);
        response["completed_calls"] = json!(results.len());
        response["total_calls"] = json!(calls.len());
        response["segments_completed"] = json!(results.len() / BATCH_SEGMENT_CALLS);
        response["changeset_id"] = json!(changeset);
        response["calls"] = if slim_receipt {
            json!([])
        } else {
            json!(results)
        };
        if slim_receipt {
            response["slim_receipt"] = json!(true);
            response["omitted_calls"] = json!(results.len());
        }
        response["count"] = json!(results.len());
        response["ok_count"] = json!(results.len().saturating_sub(failed_calls.len()));
        response["fail_count"] = json!(failed_calls.len());
        response["all_ok"] = json!(failed_calls.is_empty());
        response["failed_calls"] = json!(failed_calls);
        response["failure_summary"] = build_failure_summary(&failed_calls);
        response["failed_reasons"] = build_failed_reasons(&failed_calls);
        response["atom_ids"] = json!(atom_ids);
        response["head"] = json!(head);
        response["execution"] = execution_report(ctx);
        return Ok(response);
    }
    let preview_value = if args
        .get("preview")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let (width, height) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| (document.state().width, document.state().height))
            .unwrap_or((256, 256));
        let request = json!({
            "region": {"x": 0.0, "y": 0.0, "width": width as f64, "height": height as f64},
            "include_image": true,
            "max_px": 4_000_000,
        });
        read_render_region(ctx, &request)?
    } else {
        Value::Null
    };
    let failed_n = failed_calls.len();
    let total_n = results.len();
    let calls_json = if slim_receipt {
        json!([])
    } else {
        json!(results)
    };
    let failure_summary = build_failure_summary(&failed_calls);
    let mut response = json!({
        "ok": failed_n == 0,
        "failed_calls": failed_calls,
        "failure_summary": failure_summary,
        "failed_reasons": build_failed_reasons(&failed_calls),
        "stroke_calls": stroke_calls,
        "painted_total": painted_total,
        "painted_clipped_total": painted_clipped_total,
        "ok_count": results.len().saturating_sub(failed_calls.len()),
        "fail_count": failed_calls.len(),
        "all_ok": failed_calls.is_empty(),
        "warnings": if failed_calls.is_empty() {
            Value::Null
        } else {
            json!([format!(
                "{}/{} 个子调用失败 ⇒ 顶层 ok 即全成（ok == all_ok，现在是 {}）；\
                 看 failed_calls（含每个的错误）",
                failed_calls.len(),
                results.len(),
                failed_calls.is_empty()
            )])
        },

        "preview": preview_value,
        "changeset_id": changeset,
        "segments_completed": results.len() / BATCH_SEGMENT_CALLS,
        "stopped_early": false,
        "memory_limits": batch_memory_limits_json(),
        "wait_for_render": batch_wait.map(Value::Bool).unwrap_or(Value::Null),
        "calls": calls_json,
        "stroke_evidence": stroke_evidence,
        "count": results.len(),
        "atom_ids": atom_ids,
        "head": head,
        "execution": execution_report(ctx),
    });
    if slim_receipt {
        response["slim_receipt"] = json!(true);
        response["omitted_calls"] = json!(total_n);
    }
    if failed_n > 0 {
        if atomic {
            let outcome = revert_changeset_atoms(ctx, &changeset);
            let (reverted, ok) = match outcome {
                Ok((count, _)) => (count, true),
                Err(_) => (0, false),
            };
            response["rolled_back"] = json!({
                "changeset_id": changeset,
                "reverted": reverted,
                "ok": ok,
            });
            response["head"] = json!(ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|document| document.head_seq())
                .unwrap_or(head));
        }
        response["error"] = json!(format!(
            "{failed_n}/{total_n} 个子调用失败，见 failed_calls"
        ));
    }
    attach_batch_memory_signal(&mut response);
    Ok(response)
}

/// ENG-01: Read current process RSS in MiB (best-effort on Linux via `/proc/self/statm`).
pub(super) fn current_process_rss_mb() -> f64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            if let Some(pages) = statm
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u64>().ok())
            {
                return ((pages * 4096) as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0;
            }
        }
    }
    0.0
}

pub(super) fn write_progress_json_atomic(path: &std::path::Path, payload: &Value) {
    let tmp = path.with_extension("progress.tmp");
    if let Ok(bytes) = serde_json::to_vec_pretty(payload) {
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        } else {
            let _ = std::fs::write(path, &bytes);
        }
    }
}

/// Opt-3: 从本地 JSONL 文件流式逐行执行工具调用（绕过 stdio 单行体积限制，按块清理瞬态缓存）。
pub(super) fn write_replay_jsonl(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use std::io::BufRead as _;

    const DEFAULT_REPLAY_MAX_LINES: usize = 20_000;
    const HARD_REPLAY_MAX_LINES: usize = 100_000;
    const DEFAULT_REPLAY_MAX_SECS: u64 = 120;
    const HARD_REPLAY_MAX_SECS: u64 = 600;

    let started = std::time::Instant::now();
    let raw_path = require_str(args, "path")?;
    let (file_bytes, _resolved_path) = crate::file_source::resolve_local_path(
        &raw_path,
        ctx.workspace.root_path(),
        crate::file_source::max_upload_bytes(),
    )?;
    let progress_file = match optional_str(args, "progress_file") {
        Some(raw) => Some(crate::tools::tools_export_guard::guarded_output_path(
            ctx, &raw,
        )?),
        None => None,
    };
    let max_lines = optional_count(args, "max_lines")?
        .map(|v| (v as usize).clamp(1, HARD_REPLAY_MAX_LINES))
        .unwrap_or(DEFAULT_REPLAY_MAX_LINES);
    let max_seconds = optional_count(args, "max_seconds")?
        .map(|v| v.clamp(1, HARD_REPLAY_MAX_SECS))
        .unwrap_or(DEFAULT_REPLAY_MAX_SECS);
    let total_file_lines: Option<usize> = if progress_file.is_some() {
        Some(
            std::io::BufReader::new(std::io::Cursor::new(&file_bytes))
                .lines()
                .map_while(std::result::Result::ok)
                .filter(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.starts_with('#')
                })
                .count(),
        )
    } else {
        None
    };
    let reader = std::io::BufReader::new(std::io::Cursor::new(file_bytes));

    let registry = match &ctx.active_profiles {
        Some(profiles) => ToolRegistry::with_profiles(profiles),
        None => ToolRegistry::full(),
    };
    let silent = optional_bool(args, "silent").unwrap_or(true);
    let wait_for_render = optional_bool(args, "wait_for_render").unwrap_or(false);
    let stop_on_error = optional_bool(args, "stop_on_error").unwrap_or(false);
    // BUG-04: Adaptive default flush_every (4K canvas >= 4M px defaults to 2000 strokes; smaller defaults to 1000)
    // to prevent high-frequency snapshot / CAS disk explosion.
    let doc_pixels = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| u64::from(d.state().width) * u64::from(d.state().height))
        .unwrap_or(0);
    let default_flush = if doc_pixels >= 4_000_000 { 2000 } else { 1000 };
    let flush_every = optional_count(args, "flush_every")?.unwrap_or(default_flush) as usize;
    let compact_intermediate = optional_bool(args, "compact_intermediate").unwrap_or(false);
    let mut last_progress_write = std::time::Instant::now();
    const DIRTY_CACHE_FLUSH_BYTES: usize = 64 * 1024 * 1024;

    let changeset = Changeset::new_id();
    let prev_changeset = ctx.changeset.replace(changeset.clone());
    let prev_silent = ctx.silent;
    let prev_wait = ctx.wait_for_render;
    ctx.silent = silent;
    ctx.set_wait_for_render(wait_for_render);

    let mut total_lines: usize = 0;
    let mut executed: usize = 0;
    let mut ok_count: usize = 0;
    let mut failed_calls: Vec<Value> = Vec::new();
    let mut failed_samples: Vec<Value> = Vec::new();
    let mut truncated_reason: Option<String> = None;

    for (idx, line_res) in reader.lines().enumerate() {
        if ctx.check_cancelled().is_err() {
            truncated_reason = Some("cancelled".to_owned());
            break;
        }
        if executed >= max_lines {
            truncated_reason = Some(format!("max_lines({max_lines}) reached"));
            break;
        }
        if started.elapsed().as_secs() >= max_seconds {
            truncated_reason = Some(format!("max_seconds({max_seconds}) reached"));
            break;
        }
        let line_no = idx + 1;
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                let err = error_response(&err_detail!(
                    InvalidArgument,
                    format!("第 {line_no} 行读取失败：{e}")
                ));
                let entry = make_failed_call_entry(line_no, "<io>", err);
                if failed_samples.len() < 50 {
                    failed_samples.push(entry.clone());
                }
                failed_calls.push(entry);
                if stop_on_error {
                    break;
                }
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        total_lines += 1;
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = error_response(&err_detail!(
                    InvalidArgument,
                    format!("第 {line_no} 行 JSON 解析失败：{e}")
                ));
                let entry = make_failed_call_entry(line_no, "<json>", err);
                if failed_samples.len() < 50 {
                    failed_samples.push(entry.clone());
                }
                failed_calls.push(entry);
                if stop_on_error {
                    break;
                }
                continue;
            }
        };
        let Some(raw_name) = parsed
            .get("tool")
            .or_else(|| parsed.get("name"))
            .and_then(Value::as_str)
        else {
            let err = error_response(&err_detail!(
                InvalidArgument,
                format!("第 {line_no} 行缺少 tool/name 字段")
            ));
            let entry = make_failed_call_entry(line_no, "<missing>", err);
            if failed_samples.len() < 50 {
                failed_samples.push(entry.clone());
            }
            failed_calls.push(entry);
            if stop_on_error {
                break;
            }
            continue;
        };
        let name = resolve_tool_alias(raw_name);
        if matches!(name, "batch" | "replay_jsonl") {
            let err = error_response(&err_detail!(
                InvalidArgument,
                format!("第 {line_no} 行不允许在 replay_jsonl 中嵌套 {name}")
            ));
            let entry = make_failed_call_entry(line_no, name, err);
            if failed_samples.len() < 50 {
                failed_samples.push(entry.clone());
            }
            failed_calls.push(entry);
            if stop_on_error {
                break;
            }
            continue;
        }
        let arguments = parsed
            .get("arguments")
            .or_else(|| parsed.get("args"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        executed += 1;
        let call_outcome = match registry.get(name) {
            Some(spec) => match validate_args(spec, &arguments) {
                Ok(()) => dispatch(spec, ctx, &arguments),
                Err(e) => Err(e),
            },
            None => Err(err_detail!(
                InvalidArgument,
                format!("第 {line_no} 行的工具 {name} 不存在")
            )),
        };
        match call_outcome {
            Ok(_) => ok_count += 1,
            Err(error) => {
                let mut entry = make_failed_call_entry(line_no, name, error_response(&error));
                if let Some(b) = arguments.get("brush").and_then(Value::as_str) {
                    entry["brush"] = json!(b);
                }
                if let Some(sz) = arguments.get("size").and_then(Value::as_f64) {
                    entry["size"] = json!(sz);
                }
                if failed_samples.len() < 20 {
                    failed_samples.push(entry.clone());
                }
                failed_calls.push(entry);
                if stop_on_error {
                    break;
                }
            }
        }
        if flush_every > 0 {
            let need_flush = executed % flush_every == 0
                || ctx
                    .workspace
                    .document(&ctx.doc_id)
                    .map(|d| d.bitmap_cache_stats().bytes >= DIRTY_CACHE_FLUSH_BYTES)
                    .unwrap_or(false);
            if need_flush {
                if let Ok(doc) = ctx.workspace.document_mut(&ctx.doc_id) {
                    doc.clear_transient_caches();
                }
            }
        }
        if let Some(ref pf) = progress_file {
            if last_progress_write.elapsed() >= std::time::Duration::from_secs(5) {
                let elapsed_sec = started.elapsed().as_secs_f64();
                let total = total_file_lines.unwrap_or(executed).max(1);
                let rate = executed as f64 / elapsed_sec.max(0.001);
                let eta_sec = ((total.saturating_sub(executed)) as f64 / rate.max(0.001)).max(0.0);
                write_progress_json_atomic(
                    pf,
                    &json!({
                        "phase": "replay_jsonl",
                        "done_strokes": executed,
                        "total_strokes": total,
                        "ok_count": ok_count,
                        "fail_count": failed_calls.len(),
                        "percent": (((executed as f64 / total as f64) * 100.0).min(100.0) * 10.0).round() / 10.0,
                        "elapsed_sec": (elapsed_sec * 10.0).round() / 10.0,
                        "eta_sec": (eta_sec * 10.0).round() / 10.0,
                        "rss_mb": current_process_rss_mb(),
                    }),
                );
                last_progress_write = std::time::Instant::now();
            }
        }
    }
    if let Some(ref pf) = progress_file {
        let elapsed_sec = started.elapsed().as_secs_f64();
        write_progress_json_atomic(
            pf,
            &json!({
                "phase": "completed",
                "done_strokes": executed,
                "total_strokes": total_file_lines.unwrap_or(executed),
                "ok_count": ok_count,
                "fail_count": failed_calls.len(),
                "percent": 100.0,
                "elapsed_sec": (elapsed_sec * 10.0).round() / 10.0,
                "eta_sec": 0.0,
                "rss_mb": current_process_rss_mb(),
            }),
        );
    }

    // PERF-02: Automatically trim transient/historical tile caches after replay completes
    // so the same process can proceed directly to export_timelapse without OOM.
    if let Ok(doc) = ctx.workspace.document_mut(&ctx.doc_id) {
        doc.clear_transient_caches();
    }

    ctx.changeset = prev_changeset;
    ctx.silent = prev_silent;
    ctx.set_wait_for_render(prev_wait);

    let fail_count = failed_calls.len();
    let compacted_blobs = if compact_intermediate && fail_count == 0 {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        ctx.workspace
            .collect_garbage_with_ttl(now_ms, 0)
            .map(|(report, _)| report.deleted.len())
            .unwrap_or(0)
    } else {
        0
    };
    let head = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|d| d.head_seq())
        .unwrap_or(0);
    Ok(json!({
        "path": raw_path,
        "changeset_id": changeset,
        "total_lines": total_lines,
        "executed": executed,
        "ok_count": ok_count,
        "fail_count": fail_count,
        "all_ok": fail_count == 0 && truncated_reason.is_none(),
        "head": head,
        "flush_every": flush_every,
        "compacted_blobs": compacted_blobs,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "truncated": truncated_reason.is_some(),
        "truncated_reason": truncated_reason,
        "failure_summary": build_failure_summary(&failed_calls),
        "failed_reasons": build_failed_reasons(&failed_calls),
        "failed_samples": failed_samples,
    }))
}
