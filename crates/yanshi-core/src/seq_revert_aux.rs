//! `IncrementalFolder` 针对选区/蒙版/锚点/样式/检查点/元数据的 `Revert`/`Reapply` 快速路径（由 `seq.rs` 拆分）。

use super::*;

impl IncrementalFolder {
    pub(super) fn has_active_selection_conflict_after(
        &self,
        log: &AtomLog,
        target_seq: Seq,
        head_seq: Seq,
        selection_id: &str,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        for later in log.range_exclusive_inclusive(target_seq, head_seq) {
            if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&later.id)
            {
                continue;
            }
            if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                return true;
            }
            if later
                .payload
                .get("selection_id")
                .and_then(serde_json::Value::as_str)
                == Some(selection_id)
            {
                return true;
            }
            if later.kind == AtomKind::UpdateMask
                && later
                    .payload
                    .get("mask_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(selection_id)
            {
                return true;
            }
        }
        false
    }

    pub(super) fn has_active_mask_conflict_after(
        &self,
        log: &AtomLog,
        target_seq: Seq,
        head_seq: Seq,
        mask_id: &str,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        for later in log.range_exclusive_inclusive(target_seq, head_seq) {
            if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&later.id)
            {
                continue;
            }
            if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                return true;
            }
            if later
                .payload
                .get("mask_id")
                .and_then(serde_json::Value::as_str)
                == Some(mask_id)
            {
                return true;
            }
            if later
                .payload
                .get("selection_id")
                .and_then(serde_json::Value::as_str)
                == Some(mask_id)
            {
                return true;
            }
            if later.kind == AtomKind::SetProperty
                && later.payload.get("key").and_then(serde_json::Value::as_str) == Some("mask_id")
                && later
                    .payload
                    .get("value")
                    .and_then(serde_json::Value::as_str)
                    == Some(mask_id)
            {
                return true;
            }
        }
        false
    }

    pub(super) fn replay_selection_before_target(
        &self,
        log: &AtomLog,
        base: &mut DocumentState,
        selection_id: &str,
        target_seq: Seq,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        let mut chain: Vec<&Atom> = Vec::new();
        let mut found_create = false;
        for earlier in log
            .range_exclusive_inclusive(self.origin, target_seq.saturating_sub(1))
            .iter()
            .rev()
        {
            if matches!(earlier.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&earlier.id)
            {
                continue;
            }
            let matches_sel = earlier
                .payload
                .get("selection_id")
                .and_then(serde_json::Value::as_str)
                == Some(selection_id);
            let matches_mask_upd = earlier.kind == AtomKind::UpdateMask
                && earlier
                    .payload
                    .get("mask_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(selection_id);
            if !matches_sel && !matches_mask_upd {
                continue;
            }
            chain.push(earlier);
            if earlier.kind == AtomKind::CreateSelection {
                found_create = true;
                break;
            }
        }
        if !found_create {
            return false;
        }
        chain.reverse();
        let Some(saved) = base.selections.remove(selection_id) else {
            return false;
        };
        let mut ok = true;
        for a in chain {
            if crate::fold::precondition(base, a).is_err() || crate::fold::apply(base, a).is_err() {
                ok = false;
                break;
            }
        }
        if !ok {
            base.selections.insert(selection_id.to_owned(), saved);
        }
        ok
    }

    pub(super) fn fold_append_revert_reapply_create_selection(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(selection_id) = target
            .payload
            .get("selection_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_selection_conflict_after(
                log,
                target.seq,
                base.head_seq,
                selection_id,
            ) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let can_remove = base
                    .selections
                    .get(selection_id)
                    .is_some_and(|s| s.deleted_by.is_none() && s.created_by == target.id);
                if !can_remove {
                    return FoldAppend::NotApplicable(base);
                }
                base.selections.remove(selection_id);
            } else {
                if base.selections.contains_key(selection_id)
                    || crate::fold::precondition(&base, target).is_err()
                    || crate::fold::apply(&mut base, target).is_err()
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_update_selection(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(selection_id) = target
            .payload
            .get("selection_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_selection_conflict_after(
                log,
                target.seq,
                base.head_seq,
                selection_id,
            ) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let alive = base
                    .selections
                    .get(selection_id)
                    .is_some_and(|s| s.deleted_by.is_none());
                if !alive
                    || !self.replay_selection_before_target(
                        log,
                        &mut base,
                        selection_id,
                        target.seq,
                    )
                {
                    return FoldAppend::NotApplicable(base);
                }
            } else {
                let alive = base
                    .selections
                    .get(selection_id)
                    .is_some_and(|s| s.deleted_by.is_none());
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

    pub(super) fn fold_append_revert_reapply_selection_tombstone(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(selection_id) = target
            .payload
            .get("selection_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_selection_conflict_after(
                log,
                target.seq,
                base.head_seq,
                selection_id,
            ) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let Some(sel) = base.selections.get_mut(selection_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if sel.deleted_by.as_deref() != Some(target.id.as_str()) {
                    return FoldAppend::NotApplicable(base);
                }
                sel.deleted_by = None;
            } else {
                let Some(sel) = base.selections.get_mut(selection_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if sel.deleted_by.is_some() {
                    return FoldAppend::NotApplicable(base);
                }
                sel.deleted_by = Some(target.id.clone());
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_create_mask(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(mask_id) = target
            .payload
            .get("mask_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_mask_conflict_after(log, target.seq, base.head_seq, mask_id) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let in_use = base
                    .layers
                    .values()
                    .any(|l| l.deleted_by.is_none() && l.mask_id.as_deref() == Some(mask_id));
                let can_remove = !in_use
                    && base
                        .masks
                        .get(mask_id)
                        .is_some_and(|m| m.deleted_by.is_none() && m.created_by == target.id);
                if !can_remove {
                    return FoldAppend::NotApplicable(base);
                }
                base.masks.remove(mask_id);
            } else {
                if base.masks.contains_key(mask_id)
                    || crate::fold::precondition(&base, target).is_err()
                    || crate::fold::apply(&mut base, target).is_err()
                {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_update_mask(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(mask_id) = target
            .payload
            .get("mask_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        if target
            .payload
            .get("patch")
            .and_then(|p| p.get("op"))
            .and_then(serde_json::Value::as_str)
            == Some("replace_all")
        {
            return FoldAppend::NotApplicable(base);
        }
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_mask_conflict_after(log, target.seq, base.head_seq, mask_id) {
                return FoldAppend::NotApplicable(base);
            }
            let in_masks = base.masks.contains_key(mask_id);
            let in_sels = !in_masks && base.selections.contains_key(mask_id);
            if !in_masks && !in_sels {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                if in_masks {
                    let Some(mask) = base.masks.get(mask_id) else {
                        return FoldAppend::NotApplicable(base);
                    };
                    if mask.deleted_by.is_some() || mask.patches.is_empty() {
                        return FoldAppend::NotApplicable(base);
                    }
                    let Some(create_atom) = log.get(&mask.created_by) else {
                        return FoldAppend::NotApplicable(base);
                    };
                    let create_blobs = create_atom.all_blob_refs();
                    let target_blobs: Vec<crate::atom::BlobHash> =
                        target.all_blob_refs().into_iter().collect();
                    let mask = base.masks.get_mut(mask_id).expect("checked");
                    mask.patches.pop();
                    for b in &target_blobs {
                        let still_referenced =
                            create_blobs.contains(b) || mask.patches.iter().any(|p| p.blob == *b);
                        if !still_referenced {
                            mask.blobs.retain(|x| x != b);
                        }
                    }
                } else {
                    let alive = base
                        .selections
                        .get(mask_id)
                        .is_some_and(|s| s.deleted_by.is_none());
                    if !alive
                        || !self.replay_selection_before_target(log, &mut base, mask_id, target.seq)
                    {
                        return FoldAppend::NotApplicable(base);
                    }
                }
            } else {
                let alive = if in_masks {
                    base.masks
                        .get(mask_id)
                        .is_some_and(|m| m.deleted_by.is_none())
                } else {
                    base.selections
                        .get(mask_id)
                        .is_some_and(|s| s.deleted_by.is_none())
                };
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

    pub(super) fn fold_append_revert_reapply_delete_mask(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(mask_id) = target
            .payload
            .get("mask_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_mask_conflict_after(log, target.seq, base.head_seq, mask_id) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let Some(mask) = base.masks.get_mut(mask_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if mask.deleted_by.as_deref() != Some(target.id.as_str()) {
                    return FoldAppend::NotApplicable(base);
                }
                mask.deleted_by = None;
            } else {
                let Some(mask) = base.masks.get_mut(mask_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if mask.deleted_by.is_some() {
                    return FoldAppend::NotApplicable(base);
                }
                mask.deleted_by = Some(target.id.clone());
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn is_canvas_geometry_kind(kind: AtomKind) -> bool {
        matches!(
            kind,
            AtomKind::ResizeCanvasBounds
                | AtomKind::ScaleCanvas
                | AtomKind::RotateCanvas
                | AtomKind::FlipCanvas
                | AtomKind::CropCanvas
                | AtomKind::ExtendCanvas
        )
    }

    pub(super) fn has_active_anchor_conflict_after(
        &self,
        log: &AtomLog,
        target_seq: Seq,
        head_seq: Seq,
        name: &str,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        for later in log.range_exclusive_inclusive(target_seq, head_seq) {
            if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&later.id)
            {
                continue;
            }
            if later.kind == AtomKind::DeclareHead
                || crate::bake::is_bake_kind(later.kind)
                || Self::is_canvas_geometry_kind(later.kind)
            {
                return true;
            }
            if matches!(later.kind, AtomKind::SetAnchor | AtomKind::DeleteAnchor)
                && later
                    .payload
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    == Some(name)
            {
                return true;
            }
        }
        false
    }

    pub(super) fn has_active_style_conflict_after(
        &self,
        log: &AtomLog,
        target_seq: Seq,
        head_seq: Seq,
        style_id: &str,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        for later in log.range_exclusive_inclusive(target_seq, head_seq) {
            if matches!(later.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&later.id)
            {
                continue;
            }
            if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                return true;
            }
            if later
                .payload
                .get("style_id")
                .and_then(serde_json::Value::as_str)
                == Some(style_id)
            {
                return true;
            }
            if later.kind == AtomKind::SetProperty
                && later.payload.get("key").and_then(serde_json::Value::as_str) == Some("style_id")
                && later
                    .payload
                    .get("value")
                    .and_then(serde_json::Value::as_str)
                    == Some(style_id)
            {
                return true;
            }
        }
        false
    }

    pub(super) fn restore_anchor_before_target(
        &self,
        log: &AtomLog,
        base: &mut DocumentState,
        name: &str,
        target_seq: Seq,
    ) -> bool {
        let suppressed = self.actions.suppressed();
        for earlier in log
            .range_exclusive_inclusive(self.origin, target_seq.saturating_sub(1))
            .iter()
            .rev()
        {
            if matches!(earlier.kind, AtomKind::Revert | AtomKind::Reapply)
                || suppressed.contains(&earlier.id)
            {
                continue;
            }
            if Self::is_canvas_geometry_kind(earlier.kind) {
                return false;
            }
            if earlier.kind == AtomKind::DeleteAnchor
                && earlier
                    .payload
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    == Some(name)
            {
                base.anchors.remove(name);
                return true;
            }
            if earlier.kind == AtomKind::SetAnchor
                && earlier
                    .payload
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    == Some(name)
            {
                let x = earlier
                    .payload
                    .get("x")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let y = earlier
                    .payload
                    .get("y")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let note = earlier
                    .payload
                    .get("note")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                base.anchors
                    .insert(name.to_owned(), crate::state::Anchor { x, y, note });
                return true;
            }
        }
        base.anchors.remove(name);
        true
    }

    pub(super) fn fold_append_revert_reapply_set_anchor(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(name) = target
            .payload
            .get("name")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_anchor_conflict_after(log, target.seq, base.head_seq, name) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                if !self.restore_anchor_before_target(log, &mut base, name, target.seq) {
                    return FoldAppend::NotApplicable(base);
                }
            } else if crate::fold::precondition(&base, target).is_err()
                || crate::fold::apply(&mut base, target).is_err()
            {
                return FoldAppend::NotApplicable(base);
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_delete_anchor(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(name) = target
            .payload
            .get("name")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_anchor_conflict_after(log, target.seq, base.head_seq, name) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                if !self.restore_anchor_before_target(log, &mut base, name, target.seq) {
                    return FoldAppend::NotApplicable(base);
                }
            } else if crate::fold::precondition(&base, target).is_err()
                || crate::fold::apply(&mut base, target).is_err()
            {
                return FoldAppend::NotApplicable(base);
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_create_style(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(style_id) = target
            .payload
            .get("style_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_style_conflict_after(log, target.seq, base.head_seq, style_id) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let in_use =
                    base.style.as_deref() == Some(style_id)
                        || base.layers.values().any(|l| {
                            l.deleted_by.is_none() && l.style.as_deref() == Some(style_id)
                        })
                        || base.objects.values().any(|o| {
                            o.deleted_by.is_none() && o.style.as_deref() == Some(style_id)
                        });
                let can_remove = !in_use
                    && base
                        .styles
                        .get(style_id)
                        .is_some_and(|s| s.deleted_by.is_none() && s.created_by == target.id);
                if !can_remove {
                    return FoldAppend::NotApplicable(base);
                }
                base.styles.remove(style_id);
            } else if base.styles.contains_key(style_id)
                || crate::fold::precondition(&base, target).is_err()
                || crate::fold::apply(&mut base, target).is_err()
            {
                return FoldAppend::NotApplicable(base);
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_style_tombstone(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let Some(style_id) = target
            .payload
            .get("style_id")
            .and_then(serde_json::Value::as_str)
        else {
            return FoldAppend::NotApplicable(base);
        };
        let was_suppressed = self.actions.suppressed().contains(&target.id);
        let will_suppress = atom.kind == AtomKind::Revert;
        let changed = was_suppressed != will_suppress;

        if changed {
            if self.has_active_style_conflict_after(log, target.seq, base.head_seq, style_id) {
                return FoldAppend::NotApplicable(base);
            }
            if will_suppress {
                let Some(style) = base.styles.get_mut(style_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if style.deleted_by.as_deref() != Some(target.id.as_str()) {
                    return FoldAppend::NotApplicable(base);
                }
                style.deleted_by = None;
            } else {
                let Some(style) = base.styles.get_mut(style_id) else {
                    return FoldAppend::NotApplicable(base);
                };
                if style.deleted_by.is_some() {
                    return FoldAppend::NotApplicable(base);
                }
                style.deleted_by = Some(target.id.clone());
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_checkpoint(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
        let ckpt_id = target
            .payload
            .get("checkpoint_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("ckpt_{}", target.id));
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
                if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
                if matches!(
                    later.kind,
                    AtomKind::CreateCheckpoint | AtomKind::Checkpoint
                ) {
                    let lid = later
                        .payload
                        .get("checkpoint_id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("ckpt_{}", later.id));
                    if lid == ckpt_id {
                        return FoldAppend::NotApplicable(base);
                    }
                }
            }
            if will_suppress {
                let had_earlier = log
                    .range_exclusive_inclusive(self.origin, target.seq.saturating_sub(1))
                    .iter()
                    .any(|e| {
                        !suppressed.contains(&e.id)
                            && matches!(e.kind, AtomKind::CreateCheckpoint | AtomKind::Checkpoint)
                            && e.payload
                                .get("checkpoint_id")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("ckpt_{}", e.id))
                                == ckpt_id
                    });
                if had_earlier {
                    return FoldAppend::NotApplicable(base);
                }
                base.checkpoints.remove(&ckpt_id);
            } else if crate::fold::precondition(&base, target).is_err()
                || crate::fold::apply(&mut base, target).is_err()
            {
                return FoldAppend::NotApplicable(base);
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }

    pub(super) fn fold_append_revert_reapply_noop_metadata(
        &mut self,
        log: &AtomLog,
        base: DocumentState,
        atom: &Atom,
        target: &Atom,
    ) -> FoldAppend {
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
                if later.kind == AtomKind::DeclareHead || crate::bake::is_bake_kind(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
            }
        }

        self.finish_fast_revert_reapply(log, base, atom, target, changed)
    }
}
