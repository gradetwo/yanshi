//! `IncrementalFolder` 针对图层与对象的 `Revert`/`Reapply` 快速增量折叠路径（由 `seq.rs` 拆分）。

use super::*;

impl IncrementalFolder {
    pub(super) fn fold_append_revert_reapply_move(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        if target.payload.get("data").is_some()
            || target.payload.get("layer_id").is_some()
            || target.payload.get("z_index").is_some()
        {
            return FoldAppend::NotApplicable(base);
        }
        let Some(delta_val) = target.payload.get("delta") else {
            return FoldAppend::NotApplicable(base);
        };
        let dx = delta_val
            .get("dx")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        let dy = delta_val
            .get("dy")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        if !dx.is_finite() || !dy.is_finite() {
            return FoldAppend::NotApplicable(base);
        }
        let Some(object_id) = target.object_id() else {
            return FoldAppend::NotApplicable(base);
        };
        let Some(layer_id) = base.objects.get(object_id).map(|o| o.layer_id.clone()) else {
            return FoldAppend::NotApplicable(base);
        };

        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;

        if was_suppressed != will_suppress {
            let suppressed = self.actions.suppressed();
            let after = log.range_exclusive_inclusive(target.seq, base.head_seq);
            for later in after {
                if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                    || suppressed.contains(&later.id)
                {
                    continue;
                }
                if Self::is_revert_blocking_later_atom(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
                if later.object_id() == Some(object_id) {
                    return FoldAppend::NotApplicable(base);
                }
                if later.kind == AtomKind::Tombstone
                    && later.object_id().is_none()
                    && later.layer_id() == Some(layer_id.as_str())
                {
                    return FoldAppend::NotApplicable(base);
                }
            }

            if will_suppress {
                let Some(obj) = base.objects.get_mut(object_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if obj.deleted_by.is_some()
                    || obj.versions.len() < 2
                    || obj.versions.last().map(String::as_str) != Some(target.id.as_str())
                {
                    return FoldAppend::NotApplicable(base);
                }
                let cur_tx = obj.transform.matrix[4];
                let cur_ty = obj.transform.matrix[5];
                let prev_tx = cur_tx - dx;
                let prev_ty = cur_ty - dy;
                if (prev_tx + dx).to_bits() != cur_tx.to_bits()
                    || (prev_ty + dy).to_bits() != cur_ty.to_bits()
                {
                    return FoldAppend::NotApplicable(base);
                }
                obj.versions.pop();
                obj.current_version = obj.versions.last().cloned();
                obj.transform.matrix[4] = prev_tx;
                obj.transform.matrix[5] = prev_ty;
            } else {
                let can_reapply = base.objects.get(object_id).is_some_and(|obj| {
                    obj.deleted_by.is_none() && !obj.versions.iter().any(|v| v == &target.id)
                });
                if !can_reapply {
                    return FoldAppend::NotApplicable(base);
                }
                if crate::fold::precondition(&base, target).is_err() {
                    return FoldAppend::NotApplicable(base);
                }
                if crate::fold::apply(&mut base, target).is_err() {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, was_suppressed != will_suppress)
    }

    pub(super) fn is_revert_blocking_later_atom(kind: AtomKind) -> bool {
        kind == AtomKind::DeclareHead
            || crate::bake::is_bake_kind(kind)
            || matches!(
                kind,
                AtomKind::CreateMask
                    | AtomKind::UpdateMask
                    | AtomKind::ReorderObjects
                    | AtomKind::ResizeCanvasBounds
                    | AtomKind::ScaleCanvas
                    | AtomKind::RotateCanvas
                    | AtomKind::FlipCanvas
                    | AtomKind::CropCanvas
                    | AtomKind::ExtendCanvas
            )
    }

    pub(super) fn finish_fast_revert_reapply(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
        changed: bool,
    ) -> FoldAppend {
        let _ = self
            .actions
            .extend(std::slice::from_ref(atom), log, self.origin);
        if changed {
            self.cache.discard_from(target.seq);
            self.stride.retain(|(seq, _)| *seq < target.seq);
        }
        base.head_seq = base.head_seq.max(atom.seq);
        base.head_atom = Some(atom.id.clone());
        self.append_head_seq = Some(atom.seq);
        self.incremental_steps += 1;
        self.replayed_atoms += 1;
        let base_warnings = self
            .last
            .as_ref()
            .map(|last| last.warnings.as_slice())
            .unwrap_or(&[]);
        FoldAppend::Applied(StateAt {
            seq: atom.seq,
            origin_seq: self.origin,
            state: base,
            suppressed: self.reported_suppressed(),
            warnings: chain_warnings(base_warnings, &self.append_warnings),
        })
    }

    pub(super) fn has_active_object_conflict_after(
        &self,
        log: &AtomLog,
        after_seq: Seq,
        head_seq: Seq,
        object_id: &str,
        layer_id: &str,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        for later in log.range_exclusive_inclusive(after_seq, head_seq) {
            if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&later.id)
            {
                continue;
            }
            if Self::is_revert_blocking_later_atom(later.kind) {
                return true;
            }
            if later.object_id() == Some(object_id) {
                return true;
            }
            if later.kind == AtomKind::Tombstone
                && later.object_id().is_none()
                && later.layer_id() == Some(layer_id)
            {
                return true;
            }
        }
        false
    }

    pub(super) fn fold_append_revert_reapply_transform(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        if target.payload.get("delta").is_some()
            || target.payload.get("data").is_some()
            || target.payload.get("layer_id").is_some()
            || target.payload.get("z_index").is_some()
            || target.payload.get("transform").is_none()
        {
            return FoldAppend::NotApplicable(base);
        }
        let Some(object_id) = target.object_id() else {
            return FoldAppend::NotApplicable(base);
        };
        let Some(layer_id) = base.objects.get(object_id).map(|o| o.layer_id.clone()) else {
            return FoldAppend::NotApplicable(base);
        };

        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_object_conflict_after(
                log,
                target.seq,
                base.head_seq,
                object_id,
                &layer_id,
            ) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let Some(obj) = base.objects.get_mut(object_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if obj.deleted_by.is_some()
                    || obj.versions.len() < 2
                    || obj.versions.last().map(String::as_str) != Some(target.id.as_str())
                {
                    return FoldAppend::NotApplicable(base);
                }
                let prev_id = &obj.versions[obj.versions.len() - 2];
                let Some(prev_atom) = log.get(prev_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                let can_read_prev = (prev_atom.kind == AtomKind::Transform
                    && prev_atom.payload.get("delta").is_none()
                    && prev_atom.payload.get("transform").is_some())
                    || (obj.versions.len() == 2 && prev_atom.id == obj.created_by);
                if !can_read_prev {
                    return FoldAppend::NotApplicable(base);
                }
                let prev_transform = crate::fold::transform_from_payload(&prev_atom.payload);
                obj.versions.pop();
                obj.current_version = obj.versions.last().cloned();
                obj.transform = prev_transform;
            } else {
                let can_reapply = base.objects.get(object_id).is_some_and(|obj| {
                    obj.deleted_by.is_none() && !obj.versions.iter().any(|v| v == &target.id)
                });
                if !can_reapply
                    || crate::fold::precondition(&base, target).is_err()
                    || crate::fold::apply(&mut base, target).is_err()
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_set_background(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            let after = log.range_exclusive_inclusive(target.seq, base.head_seq);
            let mut overridden_after = false;
            for later in after {
                if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
                if self.actions.suppressed().contains(&later.id) {
                    continue;
                }
                if later.kind == AtomKind::SetBackground {
                    overridden_after = true;
                }
            }
            if !overridden_after {
                if will_suppress {
                    let mut restored = None;
                    let before =
                        log.range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1));
                    for prev in before.iter().rev() {
                        if self.actions.suppressed().contains(&prev.id) {
                            continue;
                        }
                        if prev.kind == AtomKind::SetBackground {
                            if let Some(bg) = prev.payload.get("background") {
                                restored = Some(bg.clone());
                                break;
                            }
                            return FoldAppend::NotApplicable(base);
                        }
                        if prev.kind == AtomKind::CreateDocument {
                            restored = Some(
                                prev.payload
                                    .get("background")
                                    .cloned()
                                    .unwrap_or(serde_json::Value::Null),
                            );
                            break;
                        }
                    }
                    let Some(bg) = restored else {
                        return FoldAppend::NotApplicable(base);
                    };
                    base.background = bg;
                } else {
                    let Some(bg) = target.payload.get("background") else {
                        return FoldAppend::NotApplicable(base);
                    };
                    base.background = bg.clone();
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_reorder_layers(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Ok(order) = crate::fold::payload_ids(&target.payload, "order") else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            let affected: std::collections::HashSet<&str> =
                order.iter().map(String::as_str).collect();
            let after = log.range_exclusive_inclusive(target.seq, base.head_seq);
            for later in after {
                if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
                if self.actions.suppressed().contains(&later.id) {
                    continue;
                }
                match later.kind {
                    AtomKind::ReorderLayers | AtomKind::CreateLayer => {
                        return FoldAppend::NotApplicable(base);
                    }
                    AtomKind::SetProperty
                        if later.object_id().is_none()
                            && later.layer_id().is_some_and(|lid| affected.contains(lid)) =>
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                    _ => {}
                }
            }
            if will_suppress {
                let mut need_z: std::collections::HashMap<String, Option<i64>> = order
                    .iter()
                    .filter(|lid| base.layers.contains_key(lid.as_str()))
                    .map(|lid| (lid.clone(), None))
                    .collect();
                let mut need_upd: std::collections::HashMap<String, Option<Option<String>>> =
                    need_z.keys().map(|lid| (lid.clone(), None)).collect();
                let mut rem_z = need_z.len();
                let mut rem_upd = need_upd.len();

                let before =
                    log.range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1));
                for prev in before.iter().rev() {
                    if rem_z == 0 && rem_upd == 0 {
                        break;
                    }
                    if self.actions.suppressed().contains(&prev.id) {
                        continue;
                    }
                    match prev.kind {
                        AtomKind::ReorderLayers => {
                            let Ok(prev_order) = crate::fold::payload_ids(&prev.payload, "order")
                            else {
                                return FoldAppend::NotApplicable(base);
                            };
                            for (idx, lid) in prev_order.iter().enumerate() {
                                if let Some(slot) = need_z.get_mut(lid) {
                                    if slot.is_none() {
                                        *slot = Some(idx as i64);
                                        rem_z -= 1;
                                    }
                                }
                                if let Some(slot) = need_upd.get_mut(lid) {
                                    if slot.is_none() {
                                        *slot = Some(Some(prev.id.clone()));
                                        rem_upd -= 1;
                                    }
                                }
                            }
                        }
                        AtomKind::SetProperty if prev.object_id().is_none() => {
                            if let Some(lid) = prev.layer_id() {
                                if let Some(slot) = need_upd.get_mut(lid) {
                                    if slot.is_none() {
                                        *slot = Some(Some(prev.id.clone()));
                                        rem_upd -= 1;
                                    }
                                }
                            }
                        }
                        AtomKind::CreateLayer => {
                            if let Some(lid) = prev.layer_id() {
                                if let Some(slot) = need_z.get_mut(lid) {
                                    if slot.is_none() {
                                        let Some(z) =
                                            prev.payload.get("z_index").and_then(|v| v.as_u64())
                                        else {
                                            return FoldAppend::NotApplicable(base);
                                        };
                                        *slot = Some(z as i64);
                                        rem_z -= 1;
                                    }
                                }
                                if let Some(slot) = need_upd.get_mut(lid) {
                                    if slot.is_none() {
                                        *slot = Some(None);
                                        rem_upd -= 1;
                                    }
                                }
                            }
                        }
                        AtomKind::CreateDocument => {
                            if let Some(slot) = need_z.get_mut("layer_default") {
                                if slot.is_none() {
                                    *slot = Some(0);
                                    rem_z -= 1;
                                }
                            }
                            if let Some(slot) = need_upd.get_mut("layer_default") {
                                if slot.is_none() {
                                    *slot = Some(None);
                                    rem_upd -= 1;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if rem_z != 0 || rem_upd != 0 {
                    return FoldAppend::NotApplicable(base);
                }
                for (lid, z_opt) in need_z {
                    if let (Some(z), Some(upd), Some(layer)) = (
                        z_opt,
                        need_upd.remove(&lid).flatten(),
                        base.layers.get_mut(&lid),
                    ) {
                        layer.z_index = z;
                        layer.updated_by = upd;
                    }
                }
            } else {
                for (index, lid) in order.iter().enumerate() {
                    if let Some(layer) = base.layers.get_mut(lid) {
                        layer.z_index = index as i64;
                        layer.updated_by = Some(target.id.clone());
                    }
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_reorder_objects(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Ok(order) = crate::fold::payload_ids(&target.payload, "order") else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            let affected: std::collections::HashSet<&str> =
                order.iter().map(String::as_str).collect();
            let after = log.range_exclusive_inclusive(target.seq, base.head_seq);
            for later in after {
                if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
                if self.actions.suppressed().contains(&later.id) {
                    continue;
                }
                match later.kind {
                    AtomKind::ReorderObjects => {
                        if let Ok(later_order) = crate::fold::payload_ids(&later.payload, "order") {
                            if later_order
                                .iter()
                                .any(|oid| affected.contains(oid.as_str()))
                            {
                                return FoldAppend::NotApplicable(base);
                            }
                        } else {
                            return FoldAppend::NotApplicable(base);
                        }
                    }
                    AtomKind::SetProperty
                        if later.payload.get("key").and_then(|v| v.as_str()) == Some("z_index")
                            && later.object_id().is_some_and(|oid| affected.contains(oid)) =>
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                    _ => {}
                }
            }

            if will_suppress {
                let mut need_z: std::collections::HashMap<String, Option<i64>> = order
                    .iter()
                    .filter(|oid| base.objects.contains_key(oid.as_str()))
                    .map(|oid| (oid.clone(), None))
                    .collect();
                let mut rem = need_z.len();
                let before =
                    log.range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1));
                for prev in before.iter().rev() {
                    if rem == 0 {
                        break;
                    }
                    if self.actions.suppressed().contains(&prev.id) {
                        continue;
                    }
                    match prev.kind {
                        AtomKind::ReorderObjects => {
                            let Ok(prev_order) = crate::fold::payload_ids(&prev.payload, "order")
                            else {
                                return FoldAppend::NotApplicable(base);
                            };
                            for (idx, oid) in prev_order.iter().enumerate() {
                                if let Some(slot) = need_z.get_mut(oid) {
                                    if slot.is_none() {
                                        *slot = Some(idx as i64);
                                        rem -= 1;
                                    }
                                }
                            }
                        }
                        AtomKind::SetProperty
                            if prev.payload.get("key").and_then(|v| v.as_str())
                                == Some("z_index") =>
                        {
                            if let Some(oid) = prev.object_id() {
                                if let Some(slot) = need_z.get_mut(oid) {
                                    if slot.is_none() {
                                        let Some(z) =
                                            prev.payload.get("value").and_then(|v| v.as_i64())
                                        else {
                                            return FoldAppend::NotApplicable(base);
                                        };
                                        *slot = Some(z);
                                        rem -= 1;
                                    }
                                }
                            }
                        }
                        kind if is_simple_object_create(kind)
                            || matches!(
                                kind,
                                AtomKind::CreateObject
                                    | AtomKind::ImportImage
                                    | AtomKind::Retouch
                                    | AtomKind::Liquify
                            ) =>
                        {
                            if let Some(oid) = prev.object_id() {
                                if let Some(slot) = need_z.get_mut(oid) {
                                    if slot.is_none() {
                                        let z = prev
                                            .payload
                                            .get("z_index")
                                            .and_then(|v| v.as_i64())
                                            .unwrap_or(0);
                                        *slot = Some(z);
                                        rem -= 1;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if rem != 0 {
                    return FoldAppend::NotApplicable(base);
                }
                for (oid, z_opt) in need_z {
                    if let (Some(z), Some(obj)) = (z_opt, base.objects.get_mut(&oid)) {
                        obj.z_index = z;
                    }
                }
            } else {
                for (index, oid) in order.iter().enumerate() {
                    if let Some(obj) = base.objects.get_mut(oid) {
                        obj.z_index = index as i64;
                    }
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_layer_tombstone(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        if target.object_id().is_some() {
            return FoldAppend::NotApplicable(base);
        }
        let Some(layer_id) = target.layer_id() else {
            return FoldAppend::NotApplicable(base);
        };
        if !base.layers.contains_key(layer_id) {
            return FoldAppend::NotApplicable(base);
        }

        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            // Collect layer_id + any descendant layers.
            let mut affected_layers: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut queue = vec![layer_id.to_owned()];
            affected_layers.insert(layer_id.to_owned());
            let mut cursor = 0;
            while cursor < queue.len() {
                let current = queue[cursor].clone();
                cursor += 1;
                for layer in base.layers.values() {
                    if layer.parent_id.as_deref() == Some(current.as_str())
                        && affected_layers.insert(layer.id.clone())
                    {
                        queue.push(layer.id.clone());
                    }
                }
            }

            let after = log.range_exclusive_inclusive(target.seq, base.head_seq);
            for later in after {
                if later.kind == AtomKind::DeclareHead
                    || crate::bake::is_bake_kind(later.kind)
                    || matches!(
                        later.kind,
                        AtomKind::ResizeCanvasBounds
                            | AtomKind::ScaleCanvas
                            | AtomKind::RotateCanvas
                            | AtomKind::FlipCanvas
                            | AtomKind::CropCanvas
                            | AtomKind::ExtendCanvas
                    )
                {
                    return FoldAppend::NotApplicable(base);
                }
                if self.actions.suppressed().contains(&later.id) {
                    continue;
                }
                if later.kind == AtomKind::CreateLayer {
                    // CreateLayer without explicit z_index computes max(alive z_index) + 1.
                    if later.payload.get("z_index").is_none()
                        || later
                            .payload
                            .get("parent_id")
                            .and_then(|v| v.as_str())
                            .is_some_and(|p| affected_layers.contains(p))
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                }
                if later
                    .layer_id()
                    .is_some_and(|lid| affected_layers.contains(lid))
                {
                    return FoldAppend::NotApplicable(base);
                }
                if let Some(oid) = later.object_id() {
                    if base
                        .objects
                        .get(oid)
                        .is_some_and(|o| affected_layers.contains(&o.layer_id))
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                }
            }

            if will_suppress {
                if base
                    .layers
                    .get(layer_id)
                    .and_then(|l| l.deleted_by.as_deref())
                    != Some(target.id.as_str())
                {
                    return FoldAppend::NotApplicable(base);
                }
                for layer in base.layers.values_mut() {
                    if layer.deleted_by.as_deref() == Some(target.id.as_str()) {
                        layer.deleted_by = None;
                    }
                }
                for obj in base.objects.values_mut() {
                    if obj.deleted_by.as_deref() == Some(target.id.as_str()) {
                        obj.deleted_by = None;
                    }
                }
            } else {
                if base
                    .layers
                    .get(layer_id)
                    .is_some_and(|l| l.deleted_by.is_some())
                {
                    return FoldAppend::NotApplicable(base);
                }
                crate::fold::tombstone_layer(&mut base, layer_id, &target.id);
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_object_tombstone(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        if target.payload.get("layer_id").is_some() {
            return FoldAppend::NotApplicable(base);
        }
        let Some(object_id) = target.object_id() else {
            return FoldAppend::NotApplicable(base);
        };
        let Some(layer_id) = base.objects.get(object_id).map(|o| o.layer_id.clone()) else {
            return FoldAppend::NotApplicable(base);
        };

        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_object_conflict_after(
                log,
                target.seq,
                base.head_seq,
                object_id,
                &layer_id,
            ) {
                return FoldAppend::NotApplicable(base);
            }
            let Some(obj) = base.objects.get_mut(object_id) else {
                return FoldAppend::NotApplicable(base);
            };
            if will_suppress {
                if obj.deleted_by.as_deref() != Some(target.id.as_str()) {
                    return FoldAppend::NotApplicable(base);
                }
                obj.deleted_by = None;
            } else {
                if obj.deleted_by.is_some() {
                    return FoldAppend::NotApplicable(base);
                }
                obj.deleted_by = Some(target.id.clone());
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_create_layer(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(layer_id) = target.layer_id() else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            let suppressed = self.actions.suppressed();
            for later in log.range_exclusive_inclusive(target.seq, base.head_seq) {
                if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                    || suppressed.contains(&later.id)
                {
                    continue;
                }
                if later.kind == AtomKind::DeclareHead
                    || later.kind == AtomKind::ReorderLayers
                    || crate::bake::is_bake_kind(later.kind)
                    || matches!(
                        later.kind,
                        AtomKind::ResizeCanvasBounds
                            | AtomKind::ScaleCanvas
                            | AtomKind::RotateCanvas
                            | AtomKind::FlipCanvas
                            | AtomKind::CropCanvas
                            | AtomKind::ExtendCanvas
                    )
                {
                    return FoldAppend::NotApplicable(base);
                }
                if later.kind == AtomKind::CreateLayer
                    && (later.payload.get("z_index").is_none()
                        || later.layer_id() == Some(layer_id)
                        || later
                            .payload
                            .get("parent_id")
                            .and_then(serde_json::Value::as_str)
                            == Some(layer_id))
                {
                    return FoldAppend::NotApplicable(base);
                }
                if later.layer_id() == Some(layer_id)
                    || later
                        .payload
                        .get("parent_id")
                        .and_then(serde_json::Value::as_str)
                        == Some(layer_id)
                {
                    return FoldAppend::NotApplicable(base);
                }
                if later.kind == AtomKind::SetProperty
                    && matches!(
                        later.payload.get("key").and_then(serde_json::Value::as_str),
                        Some("layer_id" | "parent_id")
                    )
                    && later
                        .payload
                        .get("value")
                        .and_then(serde_json::Value::as_str)
                        == Some(layer_id)
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
            if base.objects.values().any(|o| o.layer_id == layer_id)
                || base
                    .layers
                    .values()
                    .any(|l| l.parent_id.as_deref() == Some(layer_id))
            {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let Some(layer) = base.layers.get(layer_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if layer.deleted_by.is_some()
                    || layer.updated_by.is_some()
                    || layer.mask_id.is_some()
                {
                    return FoldAppend::NotApplicable(base);
                }
                // Ensure no earlier unsuppressed CreateLayer with same layer_id existed.
                let has_earlier_same = log
                    .range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1))
                    .iter()
                    .any(|e| {
                        !suppressed.contains(&e.id)
                            && e.kind == AtomKind::CreateLayer
                            && e.layer_id() == Some(layer_id)
                    });
                if has_earlier_same {
                    return FoldAppend::NotApplicable(base);
                }
                base.layers.remove(layer_id);
            } else {
                if base.layers.contains_key(layer_id)
                    || crate::fold::precondition(&base, target).is_err()
                    || crate::fold::apply(&mut base, target).is_err()
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_supersede(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(object_id) = target.object_id() else {
            return FoldAppend::NotApplicable(base);
        };
        let Some(layer_id) = base.objects.get(object_id).map(|o| o.layer_id.clone()) else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_object_conflict_after(
                log,
                target.seq,
                base.head_seq,
                object_id,
                &layer_id,
            ) {
                return FoldAppend::NotApplicable(base);
            }
            if base.objects.values().any(|o| {
                o.deleted_by.is_none()
                    && matches!(
                        o.object_type,
                        crate::state::ObjectType::Instance | crate::state::ObjectType::Group
                    )
            }) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let Some(obj) = base.objects.get(object_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if obj.deleted_by.is_some()
                    || obj.versions.last().map(String::as_str) != Some(target.id.as_str())
                {
                    return FoldAppend::NotApplicable(base);
                }
                if obj.created_by == target.id {
                    base.objects.remove(object_id);
                } else {
                    // Check no ReorderObjects before target affected this object's z_index.
                    let suppressed = self.actions.suppressed();
                    let before =
                        log.range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1));
                    let has_prior_reorder = before.iter().any(|e| {
                        !suppressed.contains(&e.id)
                            && e.kind == AtomKind::ReorderObjects
                            && e.payload
                                .get("order")
                                .and_then(serde_json::Value::as_array)
                                .is_some_and(|arr| {
                                    arr.iter().any(|v| v.as_str() == Some(object_id))
                                })
                    });
                    if has_prior_reorder {
                        return FoldAppend::NotApplicable(base);
                    }
                    let version_ids: Vec<String> = obj.versions[..obj.versions.len() - 1].to_vec();
                    let mut replay_atoms: Vec<&Atom> = Vec::with_capacity(version_ids.len());
                    for vid in &version_ids {
                        let Some(a) = log.get(vid) else {
                            return FoldAppend::NotApplicable(base);
                        };
                        if matches!(a.kind, AtomKind::CreateObject)
                            && matches!(
                                a.payload.get("type").and_then(serde_json::Value::as_str),
                                Some("instance" | "group")
                            )
                        {
                            return FoldAppend::NotApplicable(base);
                        }
                        if a.kind == AtomKind::SetProperty
                            && matches!(
                                a.payload.get("key").and_then(serde_json::Value::as_str),
                                Some("group_transform" | "sync_policy" | "master_ref")
                            )
                        {
                            return FoldAppend::NotApplicable(base);
                        }
                        replay_atoms.push(a);
                    }
                    let saved = base.objects.remove(object_id).expect("checked");
                    let mut ok = true;
                    for a in replay_atoms {
                        if crate::fold::precondition(&base, a).is_err()
                            || crate::fold::apply(&mut base, a).is_err()
                        {
                            ok = false;
                            break;
                        }
                    }
                    if !ok {
                        base.objects.insert(object_id.to_owned(), saved);
                        return FoldAppend::NotApplicable(base);
                    }
                }
            } else {
                let can_reapply = base.objects.get(object_id).is_some_and(|obj| {
                    obj.deleted_by.is_none() && !obj.versions.iter().any(|v| v == &target.id)
                });
                if !can_reapply
                    || crate::fold::precondition(&base, target).is_err()
                    || crate::fold::apply(&mut base, target).is_err()
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_set_property(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(key) = target
            .payload
            .get("key")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        // Case A: Object property (visible / enabled / locked / z_index / data keys)
        if let Some(object_id) = target.object_id() {
            let unsupported_obj_key = matches!(
                key,
                "type"
                    | "metadata"
                    | "group_transform"
                    | "sync_policy"
                    | "master_ref"
                    | "style_id"
                    | "mask_id"
            );
            if unsupported_obj_key
                || target.payload.get("data").is_some()
                || target.payload.get("layer_id").is_some()
                || target.payload.get("z_index").is_some()
            {
                return FoldAppend::NotApplicable(base);
            }
            let Some(layer_id) = base.objects.get(object_id).map(|o| o.layer_id.clone()) else {
                return FoldAppend::NotApplicable(base);
            };
            if changed {
                if self.has_active_object_conflict_after(
                    log,
                    target.seq,
                    base.head_seq,
                    object_id,
                    &layer_id,
                ) {
                    return FoldAppend::NotApplicable(base);
                }
                if will_suppress {
                    let Some(obj) = base.objects.get(object_id) else {
                        return FoldAppend::NotApplicable(base);
                    };
                    if obj.deleted_by.is_some()
                        || obj.versions.len() < 2
                        || obj.versions.last().map(String::as_str) != Some(target.id.as_str())
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                    match key {
                        "visible" | "enabled" | "locked" => {
                            let default_flag = key != "locked";
                            let mut prev_flag: Option<bool> = None;
                            for prev_id in obj.versions[..obj.versions.len() - 1].iter().rev() {
                                let Some(prev_atom) = log.get(prev_id) else {
                                    return FoldAppend::NotApplicable(base);
                                };
                                if prev_atom.kind == AtomKind::SetProperty
                                    && prev_atom
                                        .payload
                                        .get("key")
                                        .and_then(serde_json::Value::as_str)
                                        == Some(key)
                                {
                                    if let Some(b) = prev_atom
                                        .payload
                                        .get("value")
                                        .and_then(serde_json::Value::as_bool)
                                    {
                                        prev_flag = Some(b);
                                        break;
                                    }
                                }
                                if prev_atom.id == obj.created_by {
                                    prev_flag = Some(
                                        prev_atom
                                            .payload
                                            .get(key)
                                            .and_then(serde_json::Value::as_bool)
                                            .unwrap_or(default_flag),
                                    );
                                    break;
                                }
                            }
                            let Some(flag) = prev_flag else {
                                return FoldAppend::NotApplicable(base);
                            };
                            let obj = base.objects.get_mut(object_id).expect("checked");
                            obj.versions.pop();
                            obj.current_version = obj.versions.last().cloned();
                            match key {
                                "visible" => obj.visible = flag,
                                "enabled" => obj.enabled = flag,
                                "locked" => obj.locked = flag,
                                _ => {}
                            }
                        }
                        "z_index" => {
                            let suppressed = self.actions.suppressed();
                            let before = log.range_exclusive_inclusive(
                                self.origin,
                                target.seq.saturating_sub(1),
                            );
                            let mut prev_z: Option<i64> = None;
                            for prev in before.iter().rev() {
                                if suppressed.contains(&prev.id) {
                                    continue;
                                }
                                if prev.kind == AtomKind::ReorderObjects {
                                    if let Ok(ord) =
                                        crate::fold::payload_ids(&prev.payload, "order")
                                    {
                                        if let Some(pos) = ord.iter().position(|id| id == object_id)
                                        {
                                            prev_z = Some(pos as i64);
                                            break;
                                        }
                                    }
                                } else if prev.object_id() == Some(object_id) {
                                    if prev.kind == AtomKind::SetProperty
                                        && prev
                                            .payload
                                            .get("key")
                                            .and_then(serde_json::Value::as_str)
                                            == Some("z_index")
                                    {
                                        if let Some(z) = prev
                                            .payload
                                            .get("value")
                                            .and_then(serde_json::Value::as_i64)
                                        {
                                            prev_z = Some(z);
                                            break;
                                        }
                                    } else if let Some(z) = prev
                                        .payload
                                        .get("z_index")
                                        .and_then(serde_json::Value::as_u64)
                                    {
                                        prev_z = Some(z as i64);
                                        break;
                                    } else if prev.id == obj.created_by {
                                        prev_z = Some(0);
                                        break;
                                    }
                                }
                            }
                            let Some(z) = prev_z else {
                                return FoldAppend::NotApplicable(base);
                            };
                            let obj = base.objects.get_mut(object_id).expect("checked");
                            obj.versions.pop();
                            obj.current_version = obj.versions.last().cloned();
                            obj.z_index = z;
                        }
                        "layer_id" => {
                            let mut prev_lid: Option<String> = None;
                            for prev_id in obj.versions[..obj.versions.len() - 1].iter().rev() {
                                let Some(prev_atom) = log.get(prev_id) else {
                                    return FoldAppend::NotApplicable(base);
                                };
                                if prev_atom.kind == AtomKind::SetProperty
                                    && prev_atom
                                        .payload
                                        .get("key")
                                        .and_then(serde_json::Value::as_str)
                                        == Some("layer_id")
                                {
                                    if let Some(lid) = prev_atom
                                        .payload
                                        .get("value")
                                        .and_then(serde_json::Value::as_str)
                                    {
                                        prev_lid = Some(lid.to_owned());
                                        break;
                                    }
                                }
                                if let Some(lid) = prev_atom.layer_id() {
                                    prev_lid = Some(lid.to_owned());
                                    break;
                                }
                            }
                            let Some(prev_lid) = prev_lid else {
                                return FoldAppend::NotApplicable(base);
                            };
                            if !base.layer_alive(&prev_lid)
                                || self.has_active_object_conflict_after(
                                    log,
                                    target.seq,
                                    base.head_seq,
                                    object_id,
                                    &prev_lid,
                                )
                            {
                                return FoldAppend::NotApplicable(base);
                            }
                            let obj = base.objects.get_mut(object_id).expect("checked");
                            obj.versions.pop();
                            obj.current_version = obj.versions.last().cloned();
                            obj.layer_id = prev_lid;
                        }
                        "transform" => {
                            let mut prev_tf: Option<crate::state::Transform> = None;
                            for prev_id in obj.versions[..obj.versions.len() - 1].iter().rev() {
                                let Some(prev_atom) = log.get(prev_id) else {
                                    return FoldAppend::NotApplicable(base);
                                };
                                if matches!(prev_atom.kind, AtomKind::Move | AtomKind::Transform) {
                                    return FoldAppend::NotApplicable(base);
                                }
                                if prev_atom.kind == AtomKind::SetProperty
                                    && prev_atom
                                        .payload
                                        .get("key")
                                        .and_then(serde_json::Value::as_str)
                                        == Some("transform")
                                {
                                    let val = prev_atom
                                        .payload
                                        .get("value")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Null);
                                    let wrapper = serde_json::json!({ "transform": val });
                                    prev_tf = Some(crate::fold::transform_from_payload(&wrapper));
                                    break;
                                }
                                if prev_atom.id == obj.created_by {
                                    prev_tf = Some(crate::fold::transform_from_payload(
                                        &prev_atom.payload,
                                    ));
                                    break;
                                }
                            }
                            let Some(tf) = prev_tf else {
                                return FoldAppend::NotApplicable(base);
                            };
                            let obj = base.objects.get_mut(object_id).expect("checked");
                            obj.versions.pop();
                            obj.current_version = obj.versions.last().cloned();
                            obj.transform = tf;
                        }
                        other_data_key => {
                            if !obj.data.is_object() {
                                return FoldAppend::NotApplicable(base);
                            }
                            let mut prev_val: Option<Option<serde_json::Value>> = None;
                            for prev_id in obj.versions[..obj.versions.len() - 1].iter().rev() {
                                let Some(prev_atom) = log.get(prev_id) else {
                                    return FoldAppend::NotApplicable(base);
                                };
                                if prev_atom.kind == AtomKind::SetProperty
                                    && prev_atom
                                        .payload
                                        .get("key")
                                        .and_then(serde_json::Value::as_str)
                                        == Some(other_data_key)
                                {
                                    prev_val = Some(Some(
                                        prev_atom
                                            .payload
                                            .get("value")
                                            .cloned()
                                            .unwrap_or(serde_json::Value::Null),
                                    ));
                                    break;
                                }
                                if prev_atom.payload.get("data").is_some()
                                    || prev_atom.id == obj.created_by
                                {
                                    let data = crate::fold::object_data(
                                        prev_atom.kind,
                                        &prev_atom.payload,
                                    );
                                    prev_val = Some(data.get(other_data_key).cloned());
                                    break;
                                }
                            }
                            let Some(found) = prev_val else {
                                return FoldAppend::NotApplicable(base);
                            };
                            let obj = base.objects.get_mut(object_id).expect("checked");
                            obj.versions.pop();
                            obj.current_version = obj.versions.last().cloned();
                            if let Some(map) = obj.data.as_object_mut() {
                                match found {
                                    Some(v) => {
                                        map.insert(other_data_key.to_owned(), v);
                                    }
                                    None => {
                                        map.remove(other_data_key);
                                    }
                                }
                            }
                        }
                    }
                } else {
                    let can_reapply = base.objects.get(object_id).is_some_and(|obj| {
                        obj.deleted_by.is_none() && !obj.versions.iter().any(|v| v == &target.id)
                    });
                    if !can_reapply
                        || crate::fold::precondition(&base, target).is_err()
                        || crate::fold::apply(&mut base, target).is_err()
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                }
            }
            return self.finish_fast_revert_reapply(log, base, atom, target, changed);
        }

        // Case B: Layer opacity / blend_mode / visible / name / locked / z_index / alpha_lock / mask_id property
        if !matches!(
            key,
            "opacity"
                | "blend_mode"
                | "visible"
                | "name"
                | "locked"
                | "z_index"
                | "alpha_lock"
                | "mask_id"
                | "metadata"
        ) {
            return FoldAppend::NotApplicable(base);
        }
        let Some(layer_id) = target.layer_id() else {
            return FoldAppend::NotApplicable(base);
        };
        if changed {
            let suppressed = self.actions.suppressed();
            for later in log.range_exclusive_inclusive(target.seq, base.head_seq) {
                if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                    || suppressed.contains(&later.id)
                {
                    continue;
                }
                if later.kind == AtomKind::DeclareHead
                    || later.kind == AtomKind::ReorderLayers
                    || crate::bake::is_bake_kind(later.kind)
                {
                    return FoldAppend::NotApplicable(base);
                }
                if key == "z_index"
                    && later.kind == AtomKind::CreateLayer
                    && later.payload.get("z_index").is_none()
                {
                    return FoldAppend::NotApplicable(base);
                }
                if later.object_id().is_none() && later.layer_id() == Some(layer_id) {
                    return FoldAppend::NotApplicable(base);
                }
            }
            if will_suppress {
                let Some(layer) = base.layers.get(layer_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if layer.deleted_by.is_some()
                    || layer.updated_by.as_deref() != Some(target.id.as_str())
                {
                    return FoldAppend::NotApplicable(base);
                }
                let mut prev_updated_by: Option<Option<String>> = None;
                let mut prev_val: Option<serde_json::Value> = None;
                for earlier in log
                    .range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1))
                    .iter()
                    .rev()
                {
                    if matches!(earlier.kind, AtomKind::Revert | AtomKind::Reapply)
                        || suppressed.contains(&earlier.id)
                    {
                        continue;
                    }
                    if earlier.kind == AtomKind::ReorderLayers {
                        if let Some(pos) = earlier
                            .payload
                            .get("order")
                            .and_then(serde_json::Value::as_array)
                            .and_then(|arr| arr.iter().position(|v| v.as_str() == Some(layer_id)))
                        {
                            if prev_updated_by.is_none() {
                                prev_updated_by = Some(Some(earlier.id.clone()));
                            }
                            if key == "z_index" && prev_val.is_none() {
                                prev_val = Some(serde_json::json!(pos as i64));
                            }
                        }
                        if prev_updated_by.is_some() && prev_val.is_some() {
                            break;
                        }
                        continue;
                    }
                    if earlier.object_id().is_some() || earlier.layer_id() != Some(layer_id) {
                        continue;
                    }
                    if earlier.kind == AtomKind::SetProperty {
                        if prev_updated_by.is_none() {
                            prev_updated_by = Some(Some(earlier.id.clone()));
                        }
                        if prev_val.is_none()
                            && earlier
                                .payload
                                .get("key")
                                .and_then(serde_json::Value::as_str)
                                == Some(key)
                        {
                            if let Some(v) = earlier.payload.get("value") {
                                prev_val = Some(v.clone());
                            }
                        }
                        if prev_updated_by.is_some() && prev_val.is_some() {
                            break;
                        }
                    } else if earlier.kind == AtomKind::CreateLayer {
                        if prev_updated_by.is_none() {
                            prev_updated_by = Some(None);
                        }
                        if prev_val.is_none() {
                            let default_val = match key {
                                "opacity" => Some(
                                    earlier
                                        .payload
                                        .get("opacity")
                                        .cloned()
                                        .unwrap_or_else(|| serde_json::json!(1.0)),
                                ),
                                "blend_mode" => Some(
                                    earlier
                                        .payload
                                        .get("blend_mode")
                                        .cloned()
                                        .unwrap_or_else(|| serde_json::json!("normal")),
                                ),
                                "visible" => Some(
                                    earlier
                                        .payload
                                        .get("visible")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Bool(true)),
                                ),
                                "name" => Some(
                                    earlier
                                        .payload
                                        .get("name")
                                        .cloned()
                                        .unwrap_or_else(|| serde_json::json!(layer_id)),
                                ),
                                "locked" => Some(
                                    earlier
                                        .payload
                                        .get("locked")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Bool(false)),
                                ),
                                "alpha_lock" => Some(
                                    earlier
                                        .payload
                                        .get("alpha_lock")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Bool(false)),
                                ),
                                "mask_id" => Some(
                                    earlier
                                        .payload
                                        .get("mask_id")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Null),
                                ),
                                "metadata" => Some(
                                    earlier
                                        .payload
                                        .get("metadata")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Null),
                                ),
                                "z_index" => earlier.payload.get("z_index").cloned(),
                                _ => None,
                            };
                            prev_val = default_val;
                        }
                        break;
                    }
                }
                let (Some(upd), Some(val)) = (prev_updated_by, prev_val) else {
                    return FoldAppend::NotApplicable(base);
                };
                if let Some(layer) = base.layers.get_mut(layer_id) {
                    crate::fold::apply_property_to_layer(layer, key, &val);
                    layer.updated_by = upd;
                }
            } else {
                let alive = base
                    .layers
                    .get(layer_id)
                    .is_some_and(|l| l.deleted_by.is_none());
                if !alive
                    || crate::fold::precondition(&base, target).is_err()
                    || crate::fold::apply(&mut base, target).is_err()
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }
}
