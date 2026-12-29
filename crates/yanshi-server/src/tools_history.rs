//! 历史查询、撤销/重做、变更集、暂存区与冲突解决工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn read_get_object_history(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let document = open_doc(ctx)?;
    let state = document.state().clone();
    let Some(object) = state.objects.get(object_id.as_str()) else {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("对象 {object_id} 不存在")
        ));
    };
    let versions: Vec<String> = object.versions.clone();
    let mut action: std::collections::BTreeMap<String, (u64, String)> =
        std::collections::BTreeMap::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Revert && atom.kind != AtomKind::Reapply {
            continue;
        }
        if let Some(target) = atom.payload.get("target").and_then(Value::as_str) {
            action.insert(target.to_owned(), (atom.seq, atom.kind.as_str().to_owned()));
        }
    }
    let by_id: std::collections::BTreeMap<String, Value> = document
        .log()
        .iter()
        .map(|atom| (atom.id.clone(), atom_summary(atom)))
        .collect();
    let chain: Vec<Value> = versions
        .iter()
        .filter_map(|atom_id| by_id.get(atom_id).cloned())
        .map(|mut summary| {
            let reverted = summary
                .get("atom_id")
                .and_then(Value::as_str)
                .and_then(|atom_id| action.get(atom_id))
                .map(|(_, kind)| kind == "revert")
                .unwrap_or(false);
            summary["reverted"] = json!(reverted);
            summary
        })
        .collect();
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "type": format!("{:?}", object.object_type).to_lowercase(),
        "deleted": object.is_deleted(),
        "versions": chain,
        "count": chain.len(),
        "head_seq": document.head_seq(),
    }))
}

pub(super) fn normalize_color(value: Option<&Value>) -> Value {
    let Some(value) = value else {
        return Value::Null;
    };
    match value {
        Value::Array(items) if items.len() >= 3 => {
            let channel = |index: usize, fallback: u64| {
                items.get(index).and_then(Value::as_u64).unwrap_or(fallback)
            };
            let alpha = items.get(3).and_then(Value::as_u64).unwrap_or(255);
            serde_json::json!({
                "r": channel(0, 0),
                "g": channel(1, 0),
                "b": channel(2, 0),
                "a": alpha,
            })
        }
        other => other.clone(),
    }
}

pub(super) fn read_get_stroke_log(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?.unwrap_or(50).min(500) as usize;
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let layer_filter = optional_str(args, "layer_id");
    let object_filter = optional_str(args, "object_id");
    let group_filter = optional_str(args, "group_id");
    let newest_first = optional_str(args, "order").as_deref() == Some("newest");
    let document = open_doc(ctx)?;
    let mut all: Vec<Value> = Vec::new();
    let mut last_action: std::collections::BTreeMap<String, (u64, bool)> =
        std::collections::BTreeMap::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Revert && atom.kind != AtomKind::Reapply {
            continue;
        }
        if let Some(target) = atom.payload.get("target").and_then(Value::as_str) {
            last_action.insert(target.to_owned(), (atom.seq, atom.kind == AtomKind::Revert));
        }
    }
    let reverted: std::collections::HashSet<String> = last_action
        .iter()
        .filter(|(_, (_, is_revert))| *is_revert)
        .map(|(id, _)| id.clone())
        .collect();
    let mut reverted_excluded = 0usize;
    for atom in document.log().iter() {
        if atom.seq <= since {
            continue;
        }
        let owned_source;
        let source = match atom.payload.get("source").filter(|value| value.is_object()) {
            Some(source) => source,
            None => {
                if !matches!(atom.kind, AtomKind::DrawStroke | AtomKind::Erase) {
                    continue;
                }
                let Some(data) = atom.payload.get("data").filter(|value| value.is_object()) else {
                    continue;
                };
                owned_source = json!({
                    "kind": "draw",
                    "points": data.get("points").cloned().unwrap_or(Value::Null),
                    "color": normalize_color(data.get("color")),
                    "size": data.get("size").cloned().unwrap_or(Value::Null),
                });
                &owned_source
            }
        };
        let source_kind = source
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(source_kind, "brush" | "medium" | "draw") {
            continue;
        }
        if layer_filter
            .as_deref()
            .is_some_and(|want| atom_layer_id(atom) != Some(want))
        {
            continue;
        }
        if object_filter
            .as_deref()
            .is_some_and(|want| atom_object_id(atom) != Some(want))
        {
            continue;
        }
        if group_filter
            .as_deref()
            .is_some_and(|want| atom.group_id.as_deref() != Some(want))
        {
            continue;
        }
        if reverted.contains(&atom.id) {
            reverted_excluded += 1;
            continue;
        }
        let points = source
            .get("points")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let point_list: Vec<&Value> = points
            .as_array()
            .map(|items| items.iter().collect())
            .unwrap_or_default();
        let coordinate = |item: Option<&&Value>| -> Value {
            let Some(item) = item else {
                return Value::Null;
            };
            let pair = item.as_array();
            match pair {
                Some(pair) => json!({
                    "x": pair.first().and_then(Value::as_f64),
                    "y": pair.get(1).and_then(Value::as_f64),
                }),
                None => Value::Null,
            }
        };
        let pressures: Vec<f64> = point_list
            .iter()
            .filter_map(|item| {
                item.as_array()
                    .and_then(|pair| pair.get(2))
                    .and_then(Value::as_f64)
            })
            .collect();
        let pressure = if pressures.is_empty() {
            Value::Null
        } else {
            let min = pressures.iter().copied().fold(f64::INFINITY, f64::min);
            let max = pressures.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            json!({
                "min": min,
                "max": max,
                "first": pressures.first(),
                "last": pressures.last(),
            })
        };
        let region = atom.payload.get("region").cloned().unwrap_or(Value::Null);
        all.push(json!({
            "seq": atom.seq,
            "atom_id": atom.id,
            "kind": source_kind,
            "layer_id": atom_layer_id(atom),
            "object_id": atom_object_id(atom),
            "message": atom.message,
            "brush": source.get("brush"),
            "medium": source.get("medium"),
            "size": source.get("size"),
            "color": normalize_color(source.get("color")),
            "color_to": source.get("color_to"),
            "hardness": source.get("hardness"),
            "opacity": source.get("opacity"),
            "smooth": source.get("smooth"),
            "seed": source.get("seed"),
            "points": points,
            "points_count": point_list.len(),
            "bbox": region,
            "first_point": coordinate(point_list.first()),
            "last_point": coordinate(point_list.last()),
            "pressure": pressure,
            "timestamp": atom.timestamp,
        }));
    }
    if newest_first {
        all.reverse();
    }
    let total = all.len();
    let page: Vec<Value> = all.into_iter().skip(offset).take(limit).collect();
    let returned = page.len();
    Ok(json!({
        "ok": true,
        "entries": page,
        "returned": returned,
        "total": total,
        "reverted_excluded": reverted_excluded,
        "offset": offset,
        "limit": limit,
        "next_offset": if offset + returned < total { json!(offset + returned) } else { Value::Null },
        "truncated": offset + returned < total,
        "note": "这是**原子日志**的视图 ✓ ⇒ 跟文档走（清 /tmp、换 session、重启都在 ✓）。                 `bbox` 是原子里的 `region` ✓；逐点 `time_ms` **没有**保存在原子里 ✗ ⇒ 只有原子时间戳 ✓。                 已撤销的原子不列，`total` 只数 live 笔；`reverted_excluded` 是被排除的已撤销笔数（`total + reverted_excluded` = 全部匹配数）✓。",
    }))
}

pub(super) fn read_find_atom(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let requested_limit = optional_count(args, "limit")?.unwrap_or(200);
    let limit = requested_limit.min(2000) as usize;
    let kind_filter = optional_str(args, "kind");
    let actor_filter = optional_str(args, "actor");
    let object_filter = optional_str(args, "object_id");
    let layer_filter = optional_str(args, "layer_id");
    let document = open_doc(ctx)?;
    let matched: Vec<&yanshi_core::Atom> = document
        .log()
        .iter()
        .filter(|atom| atom.seq > since)
        .filter(|atom| {
            kind_filter
                .as_deref()
                .is_none_or(|kind| atom.kind.as_str() == kind)
        })
        .filter(|atom| {
            actor_filter
                .as_deref()
                .is_none_or(|actor| atom.actor == actor)
        })
        .filter(|atom| {
            object_filter
                .as_deref()
                .is_none_or(|object_id| atom_object_id(atom) == Some(object_id))
        })
        .filter(|atom| {
            layer_filter
                .as_deref()
                .is_none_or(|layer_id| atom_layer_id(atom) == Some(layer_id))
        })
        .collect();
    let total = matched.len();
    let atoms: Vec<Value> = matched.into_iter().take(limit).map(atom_summary).collect();
    let next_since = atoms
        .last()
        .and_then(|atom| atom.get("seq"))
        .and_then(Value::as_u64);
    let has_more = total > limit && next_since.is_some();
    Ok(json!({
        "ok": true,
        "atoms": atoms,
        "returned": atoms.len(),
        "total_matched": total,
        "truncated": has_more,
        "limit": limit,
        "limit_requested": requested_limit,
        "limit_clamped": requested_limit as usize > limit,
        "next_since": next_since,
    }))
}

pub(super) fn read_get_diff(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let from_seq = optional_count(args, "from_seq")?.unwrap_or(0);
    let limit = optional_count(args, "limit")?.unwrap_or(500).min(5000) as usize;
    let document = open_doc(ctx)?;
    let head = document.head_seq();
    let to_seq = optional_count(args, "to_seq")?.unwrap_or(head);
    if to_seq < from_seq {
        bail_invalid!("to_seq {to_seq} 小于 from_seq {from_seq}");
    }
    let mut atoms: Vec<Value> = Vec::new();
    let mut by_kind: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut objects: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut layers: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for atom in document.log().iter() {
        if atom.seq <= from_seq || atom.seq > to_seq {
            continue;
        }
        *by_kind.entry(atom.kind.as_str().to_owned()).or_insert(0) += 1;
        if let Some(object_id) = atom_object_id(atom) {
            objects.insert(object_id.to_owned());
        }
        if let Some(layer_id) = atom_layer_id(atom) {
            layers.insert(layer_id.to_owned());
        }
        if atoms.len() < limit {
            atoms.push(atom_summary(atom));
        }
    }
    Ok(json!({
        "ok": true,
        "from_seq": from_seq,
        "to_seq": to_seq,
        "head_seq": head,
        "atoms": atoms,
        "atom_count": atoms.len(),
        "by_kind": by_kind,
        "objects": objects.into_iter().collect::<Vec<_>>(),
        "layers": layers.into_iter().collect::<Vec<_>>(),
    }))
}

pub(super) fn read_get_ancestors(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let state = document_state(ctx)?;
    if !state.objects.contains_key(object_id.as_str()) {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("对象 {object_id} 不存在")
        ));
    }
    let mut chain: Vec<Value> = Vec::new();
    let mut cursor = object_id.clone();
    let mut visited: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for _ in 0..64 {
        let master = state
            .objects
            .get(&cursor)
            .and_then(|object| object.data.get("master_ref"))
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(master) = master else { break };
        if !visited.insert(master.clone()) {
            chain.push(json!({"object_id": master, "cycle": true}));
            break;
        }
        chain.push(json!({ "object_id": master }));
        cursor = master;
    }
    Ok(json!({"ok": true, "object_id": object_id, "ancestors": chain, "count": chain.len()}))
}

pub(super) fn read_get_descendants(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let state = document_state(ctx)?;
    if !state.objects.contains_key(object_id.as_str()) {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("对象 {object_id} 不存在")
        ));
    }
    let descendants = yanshi_render::dirty::dependents_of(&state, &object_id);
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "descendants": descendants,
        "count": descendants.len(),
    }))
}

pub(super) fn read_get_changesets(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?.unwrap_or(100).min(1000) as usize;
    let document = open_doc(ctx)?;
    let mut order: Vec<String> = Vec::new();
    let mut grouped: std::collections::BTreeMap<String, Vec<(u64, String, String)>> =
        std::collections::BTreeMap::new();
    for atom in document.log().atoms() {
        let Some(changeset) = atom.changeset_id.clone() else {
            continue;
        };
        let entry = grouped.entry(changeset.clone()).or_default();
        if entry.is_empty() {
            order.push(changeset);
        }
        entry.push((atom.seq, atom.id.clone(), kind_label(&atom.kind)));
    }
    let changesets: Vec<Value> = order
        .iter()
        .rev()
        .take(limit)
        .map(|changeset| {
            let atoms = grouped.get(changeset).cloned().unwrap_or_default();
            json!({
                "changeset_id": changeset,
                "atoms": atoms.len(),
                "first_seq": atoms.first().map(|(seq, _, _)| *seq),
                "last_seq": atoms.last().map(|(seq, _, _)| *seq),
                "kinds": atoms.iter().map(|(_, _, kind)| kind.clone()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({"ok": true, "changesets": changesets, "count": changesets.len()}))
}

type Gesture = (Option<String>, Vec<(u64, String, String)>);

pub(super) fn collect_gestures(
    document: &crate::document::Document,
    want_alive: bool,
) -> (Vec<Gesture>, usize) {
    let mut gestures: Vec<Gesture> = Vec::new();
    let mut ignored: usize = 0;
    let all_atoms = document.log().atoms();
    let suppressed = yanshi_core::compute_suppressed(all_atoms);
    // Track the latest Revert seq that suppressed each atom so redo restores in exact reverse-undo order (LIFO).
    let mut revert_seq_by_target: std::collections::HashMap<String, u64> =
        std::collections::HashMap::new();
    for atom in all_atoms {
        if atom.kind == yanshi_core::AtomKind::Revert {
            if let Some(target) = atom
                .payload
                .get("target_atom")
                .or_else(|| atom.payload.get("atom_id"))
                .and_then(Value::as_str)
            {
                let entry = revert_seq_by_target.entry(target.to_owned()).or_insert(0);
                if atom.seq > *entry {
                    *entry = atom.seq;
                }
            }
        }
    }
    let mut atoms: Vec<&yanshi_core::Atom> = all_atoms.iter().collect();
    atoms.sort_by_key(|atom| atom.seq);
    for atom in atoms.iter().rev() {
        if matches!(
            atom.kind,
            yanshi_core::AtomKind::CreateDocument
                | yanshi_core::AtomKind::Revert
                | yanshi_core::AtomKind::Reapply
                | yanshi_core::AtomKind::DeclareHead
        ) {
            continue;
        }
        let entry = (atom.seq, atom.id.to_string(), format!("{:?}", atom.kind));
        let Some(object) = atom.object_id().map(str::to_owned).or_else(|| {
            if atom.kind == AtomKind::UpdateMask {
                atom.payload
                    .get("mask_id")
                    .and_then(Value::as_str)
                    .map(|id| format!("mask:{id}"))
            } else {
                None
            }
        }) else {
            ignored += 1;
            continue;
        };
        let is_active = !suppressed.contains(&atom.id);
        let matches = if want_alive { is_active } else { !is_active };
        if !matches {
            ignored += 1;
            continue;
        }
        match gestures.last_mut() {
            Some((last_object, items)) if *last_object == Some(object.clone()) => {
                items.push(entry);
            }
            _ => gestures.push((Some(object), vec![entry])),
        }
    }
    if !want_alive {
        // Order redoable gestures by most recently reverted first (descending revert seq).
        gestures.sort_by(|(_, a), (_, b)| {
            let ra = a
                .iter()
                .filter_map(|(_, id, _)| revert_seq_by_target.get(id).copied())
                .max()
                .unwrap_or(0);
            let rb = b
                .iter()
                .filter_map(|(_, id, _)| revert_seq_by_target.get(id).copied())
                .max()
                .unwrap_or(0);
            rb.cmp(&ra)
        });
    }
    (gestures, ignored)
}

pub(super) fn read_get_undo_status(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let document = open_doc(ctx)?;
    let (gestures, ignored) = collect_gestures(document, true);
    let (redo_gestures, _) = collect_gestures(document, false);
    Ok(json!({
        "remaining_gestures": gestures.len(),
        "redoable_gestures": redo_gestures.len(),
        "ignored_atoms": ignored,
        "note": "只读查询：没有改动任何内容（与 undo_last / redo_last 同源）",
    }))
}

pub(super) fn write_undo_last(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let requested = args
        .get("count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let document = open_doc(ctx)?;
    let (gestures, ignored) = collect_gestures(document, true);
    if gestures.is_empty() {
        return Ok(json!({
            "undone": [],
            "undone_count": 0,
            "remaining_gestures": 0,
            "message": "**没有可撤销的笔迹** ✗ ⇒ 这个文档里除了创建本身，还没有内容原子 ✓",
            "note": "**结构改动不在这里撤** ✓（例如建层/删层/重排 ✓）⇒ 用 `revert` 或 `revert_changeset` ✓",
        }));
    }
    let take = requested.min(gestures.len());
    let mut undone: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for (object, items) in gestures.iter().take(take) {
        for (seq, atom_id, kind) in items {
            if kind == "Revert" || kind == "Reapply" {
                skipped.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "reason": "历史原子本身不撤（折叠层与校验层对嵌套撤销有分歧 ⇒ 不擅自决定）" }));
                continue;
            }
            match write_history_atom(
                ctx,
                &json!({ "atom_id": atom_id }),
                yanshi_core::AtomKind::Revert,
                "atom_id",
            ) {
                Ok(_) => undone.push(
                    json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "object_id": object }),
                ),
                Err(error) => skipped.push(json!({
                    "seq": seq, "atom_id": atom_id, "kind": kind,
                    "reason": format!("{error}"),
                })),
            }
        }
    }
    let undone_count = undone.len();
    if undone_count > 0 {
        let min_undone_seq = undone
            .iter()
            .filter_map(|u| u.get("seq").and_then(Value::as_u64))
            .min()
            .unwrap_or(1);
        rollback_wetness_to_seq(&ctx.doc_id, min_undone_seq.saturating_sub(1));
        rollback_ink_dip_to_seq(&ctx.doc_id, min_undone_seq.saturating_sub(1));
    }
    Ok(json!({
        "undone": undone,
        "skipped": skipped,
        "undone_count": undone_count,
        "gestures_undone": take,
        "gestures_total": gestures.len(),
        "remaining_gestures": gestures.len().saturating_sub(take),
        "ignored_non_content_atoms": ignored,
        "hint": "要恢复就对这些 atom_id 用 `reapply`；`count` 可以一次撤多笔 ✓",
    }))
}

pub(super) fn write_redo_last(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let requested = args
        .get("count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let document = open_doc(ctx)?;
    let (gestures, ignored) = collect_gestures(document, false);
    if gestures.is_empty() {
        return Ok(json!({
            "redone": [],
            "redone_count": 0,
            "remaining_gestures": 0,
            "message": "**没有可重做的笔迹** ✗ ⇒ 没有哪一笔处于「被撤销」状态 ✓",
        }));
    }
    let take = requested.min(gestures.len());
    let mut redone: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for (object, items) in gestures.iter().take(take) {
        for (seq, atom_id, kind) in items {
            if kind == "Revert" || kind == "Reapply" {
                skipped.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "reason": "历史原子本身不重做" }));
                continue;
            }
            match write_history_atom(
                ctx,
                &json!({ "atom_id": atom_id }),
                yanshi_core::AtomKind::Reapply,
                "atom_id",
            ) {
                Ok(_) => redone.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "object_id": object })),
                Err(error) => skipped.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "reason": format!("{error}") })),
            }
        }
    }
    let redone_count = redone.len();
    Ok(json!({
        "redone": redone,
        "skipped": skipped,
        "redone_count": redone_count,
        "gestures_redone": take,
        "gestures_total": gestures.len(),
        "remaining_gestures": gestures.len().saturating_sub(take),
        "ignored_non_content_atoms": ignored,
        "hint": "再撤掉它们用 `undo_last` ✓",
    }))
}

pub(super) fn read_get_preferences(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let keys: Option<Vec<String>> = args.get("keys").and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect()
    });
    let preferences = ctx.workspace.preferences(keys.as_deref());
    let count = preferences.as_object().map(|map| map.len()).unwrap_or(0);
    Ok(json!({
        "preferences": preferences,
        "count": count,
        "persisted": ctx.workspace.is_file_backed(),
        "where": if ctx.workspace.is_file_backed() {
            "<工作区根>/preferences.json"
        } else {
            "（纯内存工作区 ⇒ 只在本次进程内有效 ✗）"
        },
    }))
}

pub(super) fn write_set_reference(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let blob_hash = require_str(args, "blob_hash")?;
    let parsed: yanshi_core::BlobHash = blob_hash.parse().map_err(|_| {
        err_detail!(InvalidArgument, format!("blob_hash 必须是 `sha256:<64 位十六进制>`（收到 `{blob_hash}`）⇒ 它会被逐字存进偏好，稍后 `analyze_region` 的 `compare_with_reference` 要用它解码参考图"))
    })?;
    if ctx.workspace.store().get(&parsed).is_err() {
        bail_invalid!("blob_hash `{blob_hash}` 是合法格式，但**这个 blob 不在存储里** ⇒ 参考图存下来也永远比不了 ⇒ 先用 `render_region` / `export_png` 产出它");
    }
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let position = args.get("position").cloned().unwrap_or(Value::Null);
    let stored = write_set_preferences(
        ctx,
        &json!({"values": {
            "reference.blob_hash": blob_hash,
            "reference.opacity": opacity,
            "reference.position": position,
        }}),
    )?;
    Ok(json!({
        "ok": true,
        "reference": {"blob_hash": blob_hash, "opacity": opacity, "position": position},
        "stored": stored,
        "note": "参考图只记在偏好里 ⇒ 文档未被改动（换进程需重设；查看器据此叠一层半透明图）",
    }))
}

pub(super) fn write_clear_reference(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let _ = args;
    let was_set = ctx
        .workspace
        .preferences(Some(&["reference.blob_hash".to_owned()]))
        .get("reference.blob_hash")
        .is_some_and(|value| !value.is_null());
    let stored = write_set_preferences(
        ctx,
        &json!({"values": {
            "reference.blob_hash": Value::Null,
            "reference.opacity": Value::Null,
            "reference.position": Value::Null,
        }}),
    )?;
    Ok(json!({
        "ok": true,
        "cleared": was_set,
        "stored": stored,
    }))
}

pub(super) fn write_set_preferences(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let raw = require_object(args, "values")?;
    let values = raw
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "values 必须是一个对象 {键: 值}"))?;
    let preferences = ctx.workspace.set_preferences(values)?;
    Ok(json!({
        "preferences": preferences,
        "persisted": ctx.workspace.is_file_backed(),
        "hint": "值为 null 表示**删除该键** ✓；这里是**合并** ✓，没提到的键不动 ✓",
    }))
}

pub(super) fn write_revert_changeset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let changeset_id = require_str(args, "changeset_id")?;
    let (targets, already_reverted) = {
        let document = open_doc(ctx)?;
        let mut targets: Vec<(String, bool)> = Vec::new();
        let mut found: usize = 0;
        let skipped_history = 0usize;
        for atom in document.log().atoms() {
            if atom.changeset_id.as_deref() != Some(changeset_id.as_str()) {
                continue;
            }
            found += 1;
            targets.push((atom.id.clone(), false));
        }
        if found == 0 {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("变更集 {changeset_id} 不存在（日志里没有属于它的原子）")
            ));
        }
        (targets, skipped_history)
    };
    let (reverted_count, revert_changeset_id) = revert_changeset_atoms(ctx, &changeset_id)?;
    Ok(json!({
        "ok": true,
        "changeset_id": changeset_id,
        "reverted": reverted_count,
        "targets": targets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        "revert_changeset_id": revert_changeset_id,
        "skipped_history_atoms": already_reverted,
    }))
}

pub(super) fn write_begin_changeset(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    match ctx.workspace.begin_changeset(&ctx.doc_id, &ctx.session) {
        Some(changeset) => Ok(json!({"ok": true, "changeset_id": changeset, "open": true})),
        None => Err(err_detail!(
            PreconditionFailed,
            "本会话已经有一个打开的变更集：先 commit_changeset 或 abort_changeset".to_owned()
        )),
    }
}

pub(super) fn write_blob_gc(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let dry_run = optional_bool(args, "dry_run").unwrap_or(true);
    let confirm = optional_bool(args, "confirm").unwrap_or(false);
    let demote = optional_bool(args, "demote").unwrap_or(false);
    let ttl_days = optional_count(args, "ttl_days")?.unwrap_or(7) as i64;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    let report = ctx.workspace.blob_lifecycle(ttl_days, now_ms)?;
    if !dry_run && !confirm {
        return Err(err_detail!(
            InvalidArgument,
            "回收是不可逆的：需要 dry_run: false **与** confirm: true 同时给".to_owned()
        ));
    }
    let mut response = json!({
        "ok": true,
        "dry_run": dry_run,
        "ttl_days": ttl_days,
        "documents_considered": report.documents_considered,
        "active": {"blobs": report.active_count, "bytes": report.active_bytes},
        "history": {"blobs": report.history_count, "bytes": report.history_bytes},
        "orphan": {"blobs": report.orphan_count, "bytes": report.orphan_bytes},
        "collectible": {"blobs": report.collectible.len(), "bytes": report.collectible_bytes},
        "hashes": {
            "active": report.active_hashes,
            "history": report.history_hashes,
            "orphan": report.orphan_hashes,
            "collectible": report.collectible,
        },
    });
    let (cold_count, cold_bytes) = ctx.workspace.store().cold_stats();
    response["cold"] = json!({"blobs": cold_count, "bytes": cold_bytes});
    if !dry_run {
        let (removed, freed) = ctx.workspace.collect_orphan_blobs(&report.collectible)?;
        response["removed"] = json!(removed);
        response["freed_bytes"] = json!(freed);
        if demote {
            let (moved, moved_bytes) = ctx.workspace.store().demote(
                &report
                    .history_hashes
                    .iter()
                    .filter_map(|text| text.parse::<yanshi_core::BlobHash>().ok())
                    .collect::<Vec<_>>(),
            )?;
            response["demoted"] = json!(moved);
            response["demoted_bytes"] = json!(moved_bytes);
            let (cold_count, cold_bytes) = ctx.workspace.store().cold_stats();
            response["cold"] = json!({"blobs": cold_count, "bytes": cold_bytes});
        }
        response["note"] = json!(
            "只删了已过 TTL 的孤儿 ✓；活跃与历史一律保留 ✓（设计 6.3 ✓）；降冷只移动历史级 ✓，读路径会自动回退到归档 ✓"
        );
    }
    Ok(response)
}

pub(super) fn parse_offline_atoms(ctx: &ToolContext<'_>, args: &Value) -> Result<Vec<Atom>> {
    let entries = require_array(args, "atoms")?;
    if entries.is_empty() {
        return Err(err_detail!(InvalidArgument, "atoms 不能为空".to_owned()));
    }
    let mut atoms = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let kind_value = entry
            .get("kind")
            .cloned()
            .ok_or_else(|| err_detail!(InvalidArgument, format!("atoms[{index}] 缺少 kind")))?;
        let kind: AtomKind = serde_json::from_value(kind_value).map_err(|error| {
            err_detail!(
                InvalidArgument,
                format!("atoms[{index}] 的 kind 无法识别：{error}")
            )
        })?;
        let payload = entry.get("payload").cloned().unwrap_or_else(|| json!({}));
        let mut atom = Atom::new(kind, ctx.actor.clone(), ctx.session.clone(), payload);
        if let Some(parents) = entry.get("parents").and_then(Value::as_array) {
            atom.parents = parents
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        atoms.push(atom);
    }
    Ok(atoms)
}

pub(super) fn stash_reason(error: &YanshiError) -> String {
    match error.context.detail.as_deref() {
        Some(detail) => format!("{:?}：{detail}", error.code),
        None => format!("{:?}", error.code),
    }
}

pub(super) fn write_submit_offline(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let atoms = parse_offline_atoms(ctx, args)?;
    let count = atoms.len();
    let validation = {
        let document = open_doc(ctx)?;
        document.validate_batch(&atoms, &ctx.actor, ctx.owner)
    };
    match validation {
        Ok(()) => {
            let changeset = yanshi_core::Changeset::new_id();
            let results = ctx.workspace.commit_changeset(
                &ctx.doc_id,
                atoms,
                &ctx.actor,
                ctx.owner,
                changeset.clone(),
            )?;
            let seqs: Vec<u64> = results.iter().map(|result| result.seq).collect();
            Ok(json!({
                "ok": true,
                "stashed": false,
                "applied": results.len(),
                "changeset_id": changeset,
                "seqs": seqs,
            }))
        }
        Err(error) => {
            let reason = stash_reason(&error);
            let stash_id =
                ctx.workspace
                    .stash(&ctx.doc_id, &ctx.actor, &ctx.session, &reason, atoms)?;
            Ok(json!({
                "ok": true,
                "stashed": true,
                "applied": 0,
                "atoms": count,
                "stash_id": stash_id,
                "reason": reason,
            }))
        }
    }
}

pub(super) fn read_list_stashes(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let entries: Vec<Value> = ctx
        .workspace
        .stashes()
        .into_iter()
        .filter(|stash| {
            ctx.owner || matches!(ctx.role, crate::token::Role::Owner) || stash.doc_id == ctx.doc_id
        })
        .map(|stash| {
            json!({
                "stash_id": stash.id,
                "doc_id": stash.doc_id,
                "actor": stash.actor,
                "created_at": stash.created_at,
                "reason": stash.reason,
                "atoms": stash.atoms.len(),
                "blob_refs": stash.blob_refs.len(),
            })
        })
        .collect();
    Ok(json!({"ok": true, "stashes": entries, "count": entries.len()}))
}

pub(super) fn write_apply_stash(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let stash_id = require_str(args, "stash_id")?;
    let entry = ctx
        .workspace
        .stashes()
        .into_iter()
        .find(|stash| stash.id == stash_id)
        .cloned()
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("悬空变更集 {stash_id} 不存在")))?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &entry.doc_id)?;
    {
        let document = ctx.workspace.document(&entry.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", entry.doc_id))
        })?;
        if let Err(error) = document.validate_batch(&entry.atoms, &ctx.actor, ctx.owner) {
            return Ok(json!({
                "ok": false,
                "applied": 0,
                "stash_id": stash_id,
                "reason": stash_reason(&error),
                "kept": true,
                "note": "重放仍然过不了校验 ⇒ 悬空变更集原样保留（不毁掉离线期间的工作）",
            }));
        }
    }
    let changeset = yanshi_core::Changeset::new_id();
    let results = ctx.workspace.commit_changeset(
        &entry.doc_id,
        entry.atoms.clone(),
        &ctx.actor,
        ctx.owner,
        changeset.clone(),
    )?;
    ctx.workspace.take_stash(&stash_id)?;
    Ok(json!({
        "ok": true,
        "applied": results.len(),
        "stash_id": stash_id,
        "changeset_id": changeset,
        "note": "按设计 12.4：强制应用可能产生视觉错误",
    }))
}

pub(super) fn write_discard_stash(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let stash_id = require_str(_args, "stash_id")?;
    if let Some(existing) = ctx
        .workspace
        .stashes()
        .into_iter()
        .find(|stash| stash.id == stash_id)
    {
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &existing.doc_id)?;
    }
    let taken = ctx.workspace.take_stash(&stash_id)?;
    match taken {
        Some(entry) => Ok(json!({
            "ok": true,
            "discarded": true,
            "stash_id": stash_id,
            "atoms": entry.atoms.len(),
            "blobs_kept": entry.blob_refs.len(),
        })),
        None => Err(err_detail!(
            ReferenceNotFound,
            format!("悬空变更集 {stash_id} 不存在")
        )),
    }
}

pub(super) fn write_resample(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let filter_name = optional_str(args, "filter").unwrap_or_else(|| "bilinear".to_owned());
    let filter = yanshi_core::resample::ResampleFilter::parse(&filter_name).ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            format!("未知滤镜 {filter_name}（可用 nearest / bilinear）")
        )
    })?;
    let (data, source_width, source_height, source_hash) = {
        let state = document_state(ctx)?;
        let object = state
            .objects
            .get(object_id.as_str())
            .ok_or_else(|| err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")))?;
        if object.is_deleted() {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 已删除")
            ));
        }
        if object.object_type != ObjectType::RasterPatch {
            bail_invalid!(
                "resample 只作用于光栅对象（raster_patch）；{object_id} 的类型是 {:?}",
                object.object_type
            );
        }
        let bitmap =
            object.data.get("bitmap").cloned().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("对象 {object_id} 没有 bitmap"))
            })?;
        let mime = bitmap
            .get("mime_type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if mime != "image/x-yanshi-raw" {
            bail_invalid!("resample 只接受原始 RGBA 位图（image/x-yanshi-raw）；{object_id} 的是 {mime} —— 转码是另一件事，本工具不猜");
        }
        let hash = bitmap
            .get("blob_hash")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    format!("对象 {object_id} 的 bitmap 缺少 blob_hash")
                )
            })?
            .to_owned();
        let width = object
            .data
            .get("width")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let height = object
            .data
            .get("height")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        if width == 0 || height == 0 {
            bail_invalid!("对象 {object_id} 的 width/height 缺失或为 0");
        }
        (object.data.clone(), width, height, hash)
    };
    let explicit_dimension = |key: &str| -> Result<Option<u32>> {
        match args.get(key).and_then(Value::as_u64) {
            None => Ok(None),
            Some(raw) => u32::try_from(raw).map(Some).map_err(|_| {
                err_detail!(InvalidArgument, format!("resample 的 {key} 是 {raw}，超过 u32 上限 {} ⇒ 不做（按 u32 回绕会得到一个完全不同的尺寸）", u32::MAX))
            }),
        }
    };
    let scale = args.get("scale").and_then(Value::as_f64);
    let explicit_w = explicit_dimension("width")?;
    let explicit_h = explicit_dimension("height")?;
    let (target_w, target_h) = match (explicit_w, explicit_h, scale) {
        (Some(w), Some(h), _) => (w, h),
        (None, None, Some(factor)) if factor > 0.0 => (
            ((source_width as f64 * factor).round() as u32).max(1),
            ((source_height as f64 * factor).round() as u32).max(1),
        ),
        _ => {
            return Err(err_detail!(
                InvalidArgument,
                "resample 需要 width 与 height，或 scale（二者之一，明确给 ✓）".to_owned()
            ))
        }
    };
    const MAX_EDGE: u32 = 16_384;
    const MAX_PIXELS: u64 = 1 << 28;
    if target_w > MAX_EDGE || target_h > MAX_EDGE {
        bail_invalid!("resample 目标 {target_w}×{target_h} 超过画布单边上限 {MAX_EDGE} ⇒ 这个尺寸必然 OOM，所以不做（要更大就分块）");
    }
    let pixels = u64::from(target_w) * u64::from(target_h);
    if pixels > MAX_PIXELS {
        bail_invalid!("resample 目标 {target_w}×{target_h} = {pixels} 像素，超过画布总像素上限 {MAX_PIXELS} ⇒ 这个尺寸必然 OOM，所以不做（要更大就分块）");
    }
    if target_w == 0 || target_h == 0 {
        return Err(err_detail!(InvalidArgument, "目标尺寸不能为 0".to_owned()));
    }
    if target_w == source_width
        && target_h == source_height
        && filter == yanshi_core::resample::ResampleFilter::Nearest
    {
        return Err(err_detail!(
            PreconditionFailed,
            "同尺寸 + nearest 是恒等变换 ⇒ 不提交无意义的原子".to_owned()
        ));
    }
    let source_hash: yanshi_core::BlobHash = source_hash.parse().map_err(|_| {
        err_detail!(
            InvalidArgument,
            "对象位图的 blob_hash 不是合法哈希".to_owned()
        )
    })?;
    let source = ctx.workspace.store().get(&source_hash)?;
    let resampled = yanshi_core::resample::resample_rgba(
        &source,
        source_width,
        source_height,
        target_w,
        target_h,
        filter,
    )
    .ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            format!(
                "位图与尺寸不符：像素 {} 字节，声明 {source_width}×{source_height}（应为 {} 字节）",
                source.len(),
                source_width as usize * source_height as usize * 4
            )
        )
    })?;
    let new_hash = ctx.workspace.store().put(&resampled)?;
    let mut new_data = data.clone();
    let region = data.get("region").cloned().unwrap_or_else(
        || json!({"x": 0.0, "y": 0.0, "w": source_width as f64, "h": source_height as f64}),
    );
    new_data["bitmap"] = json!({
        "blob_hash": new_hash.to_string(),
        "size": resampled.len(),
        "mime_type": "image/x-yanshi-raw",
    });
    new_data["width"] = json!(target_w);
    new_data["height"] = json!(target_h);
    new_data["region"] = json!({
        "x": region.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        "y": region.get("y").and_then(Value::as_f64).unwrap_or(0.0),
        "w": target_w as f64,
        "h": target_h as f64,
    });
    new_data["resampled_from"] = json!({
        "blob_hash": source_hash.to_string(),
        "width": source_width,
        "height": source_height,
        "filter": filter.name(),
    });
    let result = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id, "data": new_data, "type": "raster_patch"}),
    )?;
    let bbox = Bbox::new(0.0, 0.0, target_w as f64, target_h as f64);
    let mut value = finish_mutation(ctx, &result, Some(bbox))?;
    value["object_id"] = json!(object_id);
    value["blob_hash"] = json!(new_hash.to_string());
    value["source"] = json!({"width": source_width, "height": source_height, "blob_hash": source_hash.to_string()});
    value["target"] = json!({"width": target_w, "height": target_h});
    value["filter"] = json!(filter.name());
    Ok(value)
}

pub(super) fn write_resolve_conflict(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let resolution = require_str(args, "resolution")?;
    const RESOLUTIONS: [&str; 4] = ["keep_ours", "keep_theirs", "discard", "merge"];
    if !RESOLUTIONS.contains(&resolution.as_str()) {
        bail_invalid!(
            "未知的 resolution {resolution}（可用：{}）",
            RESOLUTIONS.join(" / ")
        );
    }
    let conflict_layer_id = match optional_str(args, "conflict_layer_id") {
        Some(id) => id,
        None => {
            let state = document_state(ctx)?;
            let found: Vec<String> = state
                .alive_layers()
                .iter()
                .filter(|layer| {
                    layer
                        .metadata
                        .get("conflict")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                })
                .map(|layer| layer.id.clone())
                .collect();
            match found.len() {
                1 => found[0].clone(),
                0 => {
                    return Err(err_detail!(
                        ReferenceNotFound,
                        "找不到冲突图层（metadata.conflict = true 的图层）".to_owned()
                    ))
                }
                _ => {
                    return Err(err_detail!(
                        InvalidArgument,
                        format!(
                            "有 {} 个冲突图层，请用 conflict_layer_id 指明（不猜 ✗）",
                            found.len()
                        )
                    ))
                }
            }
        }
    };
    let (ours, our_objects) = {
        let state = document_state(ctx)?;
        if !state.layers.contains_key(conflict_layer_id.as_str()) {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("冲突图层 {conflict_layer_id} 不存在")
            ));
        }
        let objects: Vec<String> = state
            .objects
            .values()
            .filter(|object| !object.is_deleted() && object.layer_id == conflict_layer_id)
            .map(|object| object.id.clone())
            .collect();
        let document = open_doc(ctx)?;
        let atoms: Vec<(String, AtomKind, Value)> = document
            .log()
            .iter()
            .filter(|atom| atom.actor != yanshi_core::conflict::CONFLICT_ACTOR)
            .filter(|atom| {
                atom.payload.get("layer_id").and_then(Value::as_str)
                    == Some(conflict_layer_id.as_str())
            })
            .map(|atom| (atom.id.clone(), atom.kind, atom.payload.clone()))
            .collect();
        (atoms, objects)
    };
    let opponent = optional_str(args, "opponent_atom_id");
    let formal = optional_str(args, "formal_layer_id");
    if matches!(resolution.as_str(), "keep_ours" | "discard") && opponent.is_none() {
        bail_invalid!("{resolution} 需要 opponent_atom_id（冲突错误里带的是哪个原子 ✓）");
    }
    if resolution == "keep_ours" && formal.is_none() {
        return Err(err_detail!(
            InvalidArgument,
            "keep_ours 需要 formal_layer_id：我们的对象要移回哪个正式图层".to_owned()
        ));
    }
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut moved = 0usize;
    let mut tombstoned = 0usize;
    let mut reverted_opponent = false;
    let mut failure: Option<YanshiError> = None;
    if resolution == "keep_theirs" || resolution == "discard" {
        for object_id in &our_objects {
            if let Err(error) = ctx.commit(AtomKind::Tombstone, json!({ "object_id": object_id })) {
                failure = Some(error);
                break;
            }
        }
        if failure.is_none() {
            for (atom_id, _, _) in &ours {
                match ctx.commit(AtomKind::Revert, json!({ "target": atom_id })) {
                    Ok(_) => tombstoned += 1,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
    } else if resolution == "keep_ours" {
        let formal = formal.clone().unwrap_or_default();
        for object_id in &our_objects {
            match ctx.commit(
                AtomKind::SetProperty,
                json!({"object_id": object_id, "key": "layer_id", "value": formal}),
            ) {
                Ok(_) => moved += 1,
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        if failure.is_none() {
            let object_ids: std::collections::BTreeSet<&String> = our_objects.iter().collect();
            for (atom_id, kind, payload) in &ours {
                let created_object = payload
                    .get("object_id")
                    .and_then(Value::as_str)
                    .map(|id| object_ids.contains(&id.to_owned()))
                    .unwrap_or(false);
                if created_object {
                    continue;
                }
                let mut moved_payload = payload.clone();
                moved_payload["layer_id"] = json!(formal);
                match ctx.commit(*kind, moved_payload) {
                    Ok(_) => {
                        moved += 1;
                        if let Err(error) =
                            ctx.commit(AtomKind::Revert, json!({ "target": atom_id }))
                        {
                            failure = Some(error);
                            break;
                        }
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
    }
    if failure.is_none() && matches!(resolution.as_str(), "keep_ours" | "discard") {
        if let Some(target) = opponent.clone() {
            match ctx.commit(AtomKind::Revert, json!({ "target": target })) {
                Ok(_) => reverted_opponent = true,
                Err(error) => failure = Some(error),
            }
        }
    }
    if failure.is_none() {
        match ctx.commit(
            AtomKind::Tombstone,
            json!({ "layer_id": conflict_layer_id }),
        ) {
            Ok(_) => {}
            Err(error) => failure = Some(error),
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "resolution": resolution,
        "conflict_layer_id": conflict_layer_id,
        "our_submissions": ours.len(),
        "our_objects": our_objects.len(),
        "moved_to_formal": moved,
        "tombstoned_ours": tombstoned,
        "reverted_opponent": reverted_opponent,
        "changeset_id": changeset,
    }))
}

pub(super) fn write_begin_transaction(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    match ctx.workspace.begin_transaction(&ctx.doc_id, &ctx.session) {
        Some(changeset) => Ok(json!({"ok": true, "changeset_id": changeset, "transaction": true})),
        None => Err(err_detail!(
            PreconditionFailed,
            "本会话已经有一个打开的变更集或事务：先 commit/abort 收尾".to_owned()
        )),
    }
}

pub(super) fn write_commit_transaction(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let Some(changeset) = ctx.workspace.transaction(&ctx.doc_id, &ctx.session) else {
        return Err(err_detail!(
            PreconditionFailed,
            "本会话没有打开的事务（先 begin_transaction）".to_owned()
        ));
    };
    let atoms = changeset_atom_count(ctx, &changeset)?;
    ctx.workspace.close_transaction(&ctx.doc_id, &ctx.session);
    Ok(json!({"ok": true, "changeset_id": changeset, "atoms": atoms, "transaction": false}))
}

pub(super) fn write_commit_changeset(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let Some(changeset) = ctx.workspace.close_changeset(&ctx.doc_id, &ctx.session) else {
        return Err(err_detail!(
            PreconditionFailed,
            "本会话没有打开的变更集（先 begin_changeset）".to_owned()
        ));
    };
    let atoms = changeset_atom_count(ctx, &changeset)?;
    Ok(json!({"ok": true, "changeset_id": changeset, "atoms": atoms, "open": false}))
}

pub(super) fn write_abort_changeset(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let Some(changeset) = ctx.workspace.close_changeset(&ctx.doc_id, &ctx.session) else {
        return Err(err_detail!(
            PreconditionFailed,
            "本会话没有打开的变更集（先 begin_changeset）".to_owned()
        ));
    };
    let (reverted, revert_changeset_id) = revert_changeset_atoms(ctx, &changeset)?;
    Ok(
        json!({"ok": true, "changeset_id": changeset, "reverted": reverted,
              "revert_changeset_id": revert_changeset_id, "open": false}),
    )
}

pub(super) fn changeset_atom_count(ctx: &ToolContext<'_>, changeset_id: &str) -> Result<usize> {
    let document = open_doc(ctx)?;
    Ok(document
        .log()
        .iter()
        .filter(|atom| atom.changeset_id.as_deref() == Some(changeset_id))
        .count())
}

pub(super) fn revert_changeset_atoms(
    ctx: &mut ToolContext<'_>,
    changeset_id: &str,
) -> Result<(usize, yanshi_core::ChangesetId)> {
    let targets: Vec<String> = {
        let document = open_doc(ctx)?;
        document
            .log()
            .iter()
            .filter(|atom| atom.changeset_id.as_deref() == Some(changeset_id))
            .filter(|atom| !atom.kind.is_collab())
            .map(|atom| atom.id.clone())
            .collect()
    };
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut reverted = 0usize;
    let mut failure: Option<YanshiError> = None;
    for target in &targets {
        match ctx.commit(AtomKind::Revert, json!({ "target": target })) {
            Ok(_) => reverted += 1,
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    ctx.changeset = previous;
    match failure {
        Some(error) => Err(error),
        None => Ok((reverted, changeset)),
    }
}
