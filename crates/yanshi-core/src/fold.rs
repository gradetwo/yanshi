//! 折叠求值（设计文档 5.3 / 5.4）。

use crate::atom::{payload_bool, payload_f64, payload_str, payload_u64, Atom, AtomId, AtomKind};
use crate::error::{ErrorCode, ErrorContext, Result, YanshiError};
use crate::ids::Seq;
use crate::log::AtomLog;
use crate::state::{
    Checkpoint, DeclareHead, DocumentState, HeadBase, Layer, LayerType, MaskPatchMeta, MaskPatchOp,
    Object, ObjectType, Selection, Style, Transform,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// 折叠警告类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// 级联失效：该原子的依赖已被 revert，跳过且无状态效果（设计文档 5.3）。
    CascadeInvalidation,
    /// 其他 precondition 失败（如 `create_document` 重复、`create_layer` 重名）。
    PreconditionFailed,
    /// `declare_head` 出现在被折叠区间内：其语义需由 `state@seq` 公式处理（设计文档 5.5）。
    DeclareHeadOutsideFormula,
}

/// **折叠警告滚动上限**（P-8）：累积警告向量只保留最近 [`MAX_FOLD_WARNINGS`] 条。
pub const MAX_FOLD_WARNINGS: usize = 128;

/// 折叠警告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldWarning {
    /// 触发警告的原子。
    pub atom_id: AtomId,
    /// 原子 seq。
    pub seq: Seq,
    /// 警告类型。
    pub kind: WarningKind,
    /// 细节。
    pub detail: String,
}

/// 折叠结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldResult {
    /// 折叠后的状态。
    pub state: DocumentState,
    /// 警告集合。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<FoldWarning>,
    /// 被有效 revert 撤销的原子。
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub suppressed: BTreeSet<AtomId>,
    /// 实际产生状态效果的原子（按 seq 升序）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied: Vec<AtomId>,
}

impl FoldResult {
    /// 该原子是否被 revert 撤销。
    pub fn is_suppressed(&self, atom_id: &str) -> bool {
        self.suppressed.contains(atom_id)
    }

    /// 是否无警告。
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }

    /// 指定警告类型的条数。
    pub fn warning_count(&self, kind: WarningKind) -> usize {
        self.warnings.iter().filter(|w| w.kind == kind).count()
    }
}

/// 折叠引擎：无状态，配置项极少，便于客户端与服务端共享同一实现。
#[derive(Debug, Clone, Copy, Default)]
pub struct FoldEngine {
    /// 重放上限（设计文档 6.2：普通原子重放上限 1000）。0 表示不限制。
    pub max_replay: usize,
}

impl FoldEngine {
    /// 默认引擎（不限制重放长度；上限由 `state@seq` 层按快照策略施加）。
    pub fn new() -> Self {
        Self { max_replay: 0 }
    }

    /// 设置重放上限。
    pub fn with_max_replay(mut self, max_replay: usize) -> Self {
        self.max_replay = max_replay;
        self
    }

    /// 在 `base` 之上折叠一段原子（须按 seq 升序，且区间内不含 `declare_head`）。
    pub fn fold_slice(&self, base: DocumentState, atoms: &[Atom]) -> FoldResult {
        fold_atoms(base, atoms)
    }
}

/// **E2 段折叠的落点说明**：段原语就是 [`crate::seq::IncrementalFolder::fold`]
pub fn atom_needs_previous_state(kind: AtomKind) -> bool {
    matches!(
        kind,
        AtomKind::Tombstone
            | AtomKind::Supersede
            | AtomKind::Move
            | AtomKind::Transform
            | AtomKind::SetProperty
            | AtomKind::Revert
            | AtomKind::Reapply
            | AtomKind::ReorderLayers
            | AtomKind::ReorderObjects
            | AtomKind::BakeLayer
            | AtomKind::BakeDocument
    )
}

/// **该段是否必须走逐原子路径**（E2 回退条件）：段内含 `declare_head`，
pub fn segment_needs_atomic_path(atoms: &[Atom]) -> bool {
    atoms
        .iter()
        .any(|atom| atom.kind == AtomKind::DeclareHead || atom_needs_previous_state(atom.kind))
}

/// 计算被有效 revert 撤销的原子集合（设计文档 5.3 有效集）。
pub fn compute_suppressed(atoms: &[Atom]) -> BTreeSet<AtomId> {
    EffectiveActions::from_atoms(atoms).suppressed().clone()
}

/// 有效集里的一个动作（设计文档 5.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevertAction {
    /// `revert`：目标原子失效。
    Revert,
    /// `reapply`：目标原子恢复生效。
    Reapply,
}

/// **可增量前推**的有效动作表（设计文档 5.3 有效集）。
#[derive(Debug, Default, Clone)]
pub struct EffectiveActions {
    /// 目标原子 → (seq 最大的生效动作的 seq, 动作)。
    actions: BTreeMap<AtomId, (Seq, RevertAction)>,
    /// 被有效 revert 撤销的原子。
    suppressed: BTreeSet<AtomId>,
}

impl EffectiveActions {
    /// 整表重算（与 [`compute_suppressed`] 同一趟倒序扫描）。
    pub fn from_atoms(atoms: &[Atom]) -> Self {
        let mut effective = Self::default();
        for atom in atoms.iter().rev() {
            match atom.kind {
                AtomKind::Revert => {
                    let revert_of_revert = matches!(
                        effective.actions.get(&atom.id),
                        Some((_, RevertAction::Revert))
                    );
                    if revert_of_revert {
                        effective.suppressed.insert(atom.id.clone());
                    } else if let Some(target) = atom.target_atom() {
                        effective
                            .actions
                            .entry(target.to_owned())
                            .or_insert((atom.seq, RevertAction::Revert));
                    }
                }
                AtomKind::Reapply => {
                    let revert_of_reapply = matches!(
                        effective.actions.get(&atom.id),
                        Some((_, RevertAction::Revert))
                    );
                    if revert_of_reapply {
                        effective.suppressed.insert(atom.id.clone());
                    } else if let Some(target) = atom.target_atom() {
                        effective
                            .actions
                            .entry(target.to_owned())
                            .or_insert((atom.seq, RevertAction::Reapply));
                    }
                }
                _ => {
                    if !effective.actions.is_empty()
                        && matches!(
                            effective.actions.get(&atom.id),
                            Some((_, RevertAction::Revert))
                        )
                    {
                        effective.suppressed.insert(atom.id.clone());
                    }
                }
            }
        }
        effective
    }

    /// 在尾部追加一批 `seq` 严格更大的原子；返回**撤销状态发生变化**的原子 id。
    pub fn extend(&mut self, atoms: &[Atom], log: &AtomLog, origin: Seq) -> Option<Vec<AtomId>> {
        let mut pending: Vec<(&str, Seq, RevertAction)> = Vec::new();
        for atom in atoms {
            if !matches!(atom.kind, AtomKind::Revert | AtomKind::Reapply) {
                continue;
            }
            let Some(target) = atom.target_atom() else {
                continue;
            };
            match log.get(target) {
                Some(found) if matches!(found.kind, AtomKind::Revert | AtomKind::Reapply) => {
                    return None;
                }
                Some(found) if found.seq <= origin => continue,
                Some(_) => {}
                None => continue,
            }
            let action = if atom.kind == AtomKind::Revert {
                RevertAction::Revert
            } else {
                RevertAction::Reapply
            };
            pending.push((target, atom.seq, action));
        }

        pending.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        let mut changed: Vec<AtomId> = Vec::new();
        for (target, seq, action) in pending {
            if self.set_action(target, seq, action) {
                changed.push(target.to_owned());
            }
        }
        Some(changed)
    }

    /// 当前被有效 revert 撤销的原子集合。
    pub fn suppressed(&self) -> &BTreeSet<AtomId> {
        &self.suppressed
    }

    /// 指定原子当前的最新生效动作（没有则为 `None`）。
    pub fn action_of(&self, atom_id: &str) -> Option<RevertAction> {
        self.actions.get(atom_id).map(|(_, action)| *action)
    }

    /// 登记一个动作（seq 更大者胜出），返回目标的撤销状态是否因此翻转。
    fn set_action(&mut self, target: &str, seq: Seq, action: RevertAction) -> bool {
        if let Some((existing, _)) = self.actions.get(target) {
            if *existing > seq {
                return false; // 已经有一个更晚的动作胜出。
            }
        }
        self.actions.insert(target.to_owned(), (seq, action));
        let suppressed = action == RevertAction::Revert;
        let was = self.suppressed.contains(target);
        if suppressed == was {
            return false;
        }
        if suppressed {
            self.suppressed.insert(target.to_owned());
        } else {
            self.suppressed.remove(target);
        }
        true
    }
}

/// 折叠一段原子：`base` 为起点状态，`atoms` 必须按 seq 升序。
pub fn fold_atoms(base: DocumentState, atoms: &[Atom]) -> FoldResult {
    let suppressed = compute_suppressed(atoms);
    fold_atoms_skipping(base, atoms, &suppressed)
}

pub(crate) fn apply_single_atom(
    state: &mut DocumentState,
    atom: &Atom,
    warnings: &mut Vec<FoldWarning>,
) -> bool {
    if atom.kind == AtomKind::DeclareHead {
        warnings.push(FoldWarning {
            atom_id: atom.id.clone(),
            seq: atom.seq,
            kind: WarningKind::DeclareHeadOutsideFormula,
            detail: "declare_head 需按 state@seq 公式求值（5.5）".to_owned(),
        });
        return false;
    }
    match precondition(state, atom) {
        Ok(()) => match apply(state, atom) {
            Ok(()) => true,
            Err(error) => {
                warnings.push(cascade_warning(atom, &error));
                false
            }
        },
        Err(error) => {
            warnings.push(cascade_warning(atom, &error));
            false
        }
    }
}

/// 折叠一段原子，但**跳过调用方给出的撤销集合**。
pub fn fold_atoms_skipping(
    base: DocumentState,
    atoms: &[Atom],
    suppressed: &BTreeSet<AtomId>,
) -> FoldResult {
    let suppressed: BTreeSet<AtomId> = if suppressed.is_empty() {
        BTreeSet::new()
    } else {
        atoms
            .iter()
            .filter(|atom| suppressed.contains(&atom.id))
            .map(|atom| atom.id.clone())
            .collect()
    };
    let has_suppressed = !suppressed.is_empty();
    let mut state = base;
    let mut warnings = Vec::new();
    let mut applied = Vec::with_capacity(atoms.len());
    let horizon = crate::bake::compute_bake_horizon(atoms, &suppressed);
    let has_horizon = !horizon.is_empty();
    let mut object_layer: std::collections::BTreeMap<String, String> = if !has_horizon {
        std::collections::BTreeMap::new()
    } else {
        state
            .objects
            .values()
            .map(|o| (o.id.clone(), o.layer_id.clone()))
            .collect()
    };

    for atom in atoms {
        if has_suppressed && suppressed.contains(&atom.id) {
            continue;
        }
        if has_horizon {
            if !crate::bake::is_bake_kind(atom.kind) && !crate::bake::is_bake_shell_kind(atom.kind)
            {
                let target =
                    crate::bake::bake_target_layer(atom, |id| object_layer.get(id).cloned());
                if let Some(layer_id) = target {
                    if let Some(water) = horizon.get(&layer_id) {
                        if atom.seq <= *water && crate::bake::is_bake_content_kind(atom.kind) {
                            if matches!(
                                atom.kind,
                                AtomKind::CreateObject
                                    | AtomKind::ImportImage
                                    | AtomKind::DrawStroke
                                    | AtomKind::DrawShape
                                    | AtomKind::DrawText
                                    | AtomKind::Fill
                                    | AtomKind::Erase
                                    | AtomKind::Retouch
                                    | AtomKind::Liquify
                                    | AtomKind::Supersede
                            ) {
                                if let (Some(oid), Some(lid)) = (
                                    atom.payload.get("object_id").and_then(|v| v.as_str()),
                                    atom.payload.get("layer_id").and_then(|v| v.as_str()),
                                ) {
                                    object_layer.insert(oid.to_owned(), lid.to_owned());
                                }
                            }
                            continue;
                        }
                    }
                }
            }
            if matches!(
                atom.kind,
                AtomKind::CreateObject
                    | AtomKind::ImportImage
                    | AtomKind::DrawStroke
                    | AtomKind::DrawShape
                    | AtomKind::DrawText
                    | AtomKind::Fill
                    | AtomKind::Erase
                    | AtomKind::Retouch
                    | AtomKind::Liquify
                    | AtomKind::Supersede
            ) {
                if let (Some(oid), Some(lid)) = (
                    atom.payload.get("object_id").and_then(|v| v.as_str()),
                    atom.payload.get("layer_id").and_then(|v| v.as_str()),
                ) {
                    object_layer.insert(oid.to_owned(), lid.to_owned());
                }
            }
        }
        if apply_single_atom(&mut state, atom, &mut warnings) {
            applied.push(atom.id.clone());
        }
    }
    if let Some(last) = atoms.last() {
        state.head_seq = state.head_seq.max(last.seq);
        state.head_atom = Some(last.id.clone());
    }
    FoldResult {
        state,
        warnings,
        suppressed,
        applied,
    }
}

fn cascade_warning(atom: &Atom, error: &YanshiError) -> FoldWarning {
    FoldWarning {
        atom_id: atom.id.clone(),
        seq: atom.seq,
        kind: match error.code {
            ErrorCode::PreconditionFailed | ErrorCode::ReferenceNotFound => {
                WarningKind::CascadeInvalidation
            }
            _ => WarningKind::PreconditionFailed,
        },
        detail: error
            .context
            .detail
            .clone()
            .unwrap_or_else(|| error.to_string()),
    }
}

fn err(code: ErrorCode, detail: impl Into<String>) -> YanshiError {
    YanshiError::new(code, ErrorContext::detail(detail))
}

fn required<'a>(atom: &'a Atom, key: &str) -> Result<&'a str> {
    payload_str(&atom.payload, key).ok_or_else(|| {
        err(
            ErrorCode::InvalidArgument,
            format!("{} 缺少字段 {key}", atom.kind),
        )
        .with_atom(atom.id.clone())
    })
}

fn tombstone_error(kind: &str, id: &str) -> YanshiError {
    err(
        ErrorCode::PreconditionFailed,
        format!("{kind} {id} 已被 tombstone"),
    )
}

fn missing_error<'a, I>(kind: &str, id: &str, available: I) -> YanshiError
where
    I: IntoIterator<Item = &'a String>,
{
    crate::error::missing_reference(kind, id, available)
}

/// 折叠期 precondition 检查：只依赖当前状态（设计文档 5.3）。
pub fn precondition(state: &DocumentState, atom: &Atom) -> Result<()> {
    match atom.kind {
        AtomKind::CreateDocument => {
            if state.doc_id.is_some() {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    "文档已存在，重复 create_document",
                ));
            }
        }
        AtomKind::CreateLayer => {
            let layer_id = required(atom, "layer_id")?;
            if state.layer_alive(layer_id) {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!("图层 {layer_id} 已存在"),
                ));
            }
            if let Some(parent) = payload_str(&atom.payload, "parent_id") {
                if !state.layer_alive(parent) {
                    return Err(missing_error(
                        "父图层",
                        parent,
                        state.layers.keys().filter(|id| state.layer_alive(id)),
                    ));
                }
                check_layer_parent_cycle(state, layer_id, parent)?;
            }
        }
        AtomKind::CreateObject | AtomKind::ImportImage => {
            let object_id = required(atom, "object_id")?;
            let link_target = if atom.kind == AtomKind::CreateObject
                && atom.payload.get("type").and_then(Value::as_str) == Some("instance")
            {
                atom.payload
                    .get("data")
                    .and_then(|data| data.get("master_ref"))
                    .and_then(|master_ref| master_ref.get("object_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else if atom.kind == AtomKind::SetProperty
                && atom.payload.get("key").and_then(Value::as_str) == Some("master_ref")
            {
                atom.payload
                    .get("value")
                    .and_then(|value| value.get("object_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            };
            if let Some(master) = link_target {
                check_instance_cycle(state, object_id, &master)?;
            }
            if let Some(existing) = state.objects.get(object_id) {
                if existing.is_deleted() {
                    return Err(err(
                        ErrorCode::PreconditionFailed,
                        format!(
                            "对象 {object_id} 已被删除；可用 restore_object 恢复，或经支持复活的写入路径（add_adjustment／add_filter／apply_preset 等）以同 id 重建"
                        ),
                    ));
                }
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!("对象 {object_id} 已存在"),
                ));
            }
            let layer_id = required(atom, "layer_id")?;
            if !state.layer_alive(layer_id) {
                return Err(missing_error(
                    "图层",
                    layer_id,
                    state.layers.keys().filter(|id| state.layer_alive(id)),
                ));
            }
        }
        AtomKind::DrawStroke
        | AtomKind::DrawShape
        | AtomKind::DrawText
        | AtomKind::Fill
        | AtomKind::Erase
        | AtomKind::Retouch
        | AtomKind::Liquify => {
            let object_id = required(atom, "object_id")?;
            match state.objects.get(object_id) {
                Some(object) if object.is_deleted() => {
                    return Err(tombstone_error("对象", object_id))
                }
                Some(_) => {}
                None => {
                    let layer_id = required(atom, "layer_id")?;
                    if !state.layer_alive(layer_id) {
                        return Err(missing_error(
                            "图层",
                            layer_id,
                            state.layers.keys().filter(|id| state.layer_alive(id)),
                        ));
                    }
                }
            }
        }
        AtomKind::SetAnchor => {
            let name = payload_str(&atom.payload, "name").unwrap_or_default();
            if name.is_empty() {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("{} 需要非空的 name", atom.kind)),
                )
                .with_atom(atom.id.clone()));
            }
            let Some(x) = payload_f64(&atom.payload, "x") else {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("{} 需要数值 x", atom.kind)),
                )
                .with_atom(atom.id.clone()));
            };
            let Some(y) = payload_f64(&atom.payload, "y") else {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("{} 需要数值 y", atom.kind)),
                )
                .with_atom(atom.id.clone()));
            };
            let _ = (x, y);
        }
        AtomKind::DeleteAnchor => {
            let name = payload_str(&atom.payload, "name").unwrap_or_default();
            if !state.anchors.contains_key(name) {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("{} 找不到锚点 {name}", atom.kind)),
                )
                .with_atom(atom.id.clone()));
            }
        }
        AtomKind::Supersede
        | AtomKind::Move
        | AtomKind::Transform
        | AtomKind::Tombstone
        | AtomKind::SetProperty => {
            if atom.payload.get("key").and_then(Value::as_str) == Some("master_ref") {
                if let (Some(object_id), Some(master)) = (
                    payload_str(&atom.payload, "object_id"),
                    atom.payload
                        .get("value")
                        .and_then(|value| value.get("object_id"))
                        .and_then(Value::as_str),
                ) {
                    check_instance_cycle(state, object_id, master)?;
                }
            }
            if atom.payload.get("key").and_then(Value::as_str) == Some("parent_id") {
                if let (Some(layer_id), Some(parent)) = (
                    payload_str(&atom.payload, "layer_id"),
                    atom.payload.get("value").and_then(Value::as_str),
                ) {
                    check_layer_parent_cycle(state, layer_id, parent)?;
                }
            }
            if let Some(object_id) = payload_str(&atom.payload, "object_id") {
                match state.objects.get(object_id) {
                    Some(object) if object.is_deleted() => {
                        return Err(tombstone_error("对象", object_id))
                    }
                    Some(object) => {
                        if matches!(atom.kind, AtomKind::Move | AtomKind::Transform)
                            && object.object_type == crate::state::ObjectType::Liquify
                        {
                            return Err(err(
                                ErrorCode::PreconditionFailed,
                                "液化对象未压平：transform_primitive 不变换液化网格，请先 bake_layer 固化液化后再变换",
                            ));
                        }
                        if matches!(atom.kind, AtomKind::Move | AtomKind::Transform)
                            && object.data.get("baked_base").and_then(Value::as_bool) == Some(true)
                        {
                            let cur = crate::bake::Affine2D(object.transform.matrix);
                            let allow = atom
                                .payload
                                .get("allow_non_uniform_scale")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let next = if let Some(delta) = atom.payload.get("delta") {
                                let dx = delta.get("dx").and_then(Value::as_f64).unwrap_or(0.0);
                                let dy = delta.get("dy").and_then(Value::as_f64).unwrap_or(0.0);
                                let mut m = cur.0;
                                m[4] += dx;
                                m[5] += dy;
                                crate::bake::Affine2D(m)
                            } else if atom.payload.get("transform").is_some() {
                                crate::bake::Affine2D(transform_from_payload(&atom.payload).matrix)
                            } else {
                                cur
                            };
                            if atom.payload.get("transform").is_some() {
                                crate::bake::validate_affine(next, allow)?;
                            }
                        }
                    }
                    None => return Err(missing_error("对象", object_id, state.objects.keys())),
                }
            } else if let Some(layer_id) = payload_str(&atom.payload, "layer_id") {
                match state.layers.get(layer_id) {
                    Some(layer) if layer.is_deleted() => {
                        return Err(tombstone_error("图层", layer_id))
                    }
                    Some(_) => {}
                    None => {
                        return Err(missing_error(
                            "图层",
                            layer_id,
                            state.layers.keys().filter(|id| state.layer_alive(id)),
                        ))
                    }
                }
            } else if let Some(selection_id) = payload_str(&atom.payload, "selection_id") {
                match state.selections.get(selection_id) {
                    Some(selection) if selection.is_deleted() => {
                        return Err(tombstone_error("选区", selection_id))
                    }
                    Some(_) => {}
                    None => {
                        return Err(missing_error("选区", selection_id, state.selections.keys()))
                    }
                }
            } else if let Some(mask_id) = payload_str(&atom.payload, "mask_id") {
                match state.masks.get(mask_id) {
                    Some(mask) if mask.is_deleted() => {
                        return Err(tombstone_error("蒙版", mask_id))
                    }
                    Some(_) => {}
                    None => return Err(missing_error("蒙版", mask_id, state.masks.keys())),
                }
            } else if let Some(style_id) = payload_str(&atom.payload, "style_id") {
                match state.styles.get(style_id) {
                    Some(style) if style.is_deleted() => {
                        return Err(tombstone_error("风格", style_id))
                    }
                    Some(_) => {}
                    None => return Err(missing_error("风格", style_id, state.styles.keys())),
                }
            } else if atom.kind != AtomKind::SetProperty {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("{} 需要 object_id 或 layer_id", atom.kind),
                ));
            }
            if atom.kind == AtomKind::SetProperty && payload_str(&atom.payload, "key").is_none() {
                return Err(err(ErrorCode::InvalidArgument, "set_property 缺少 key"));
            }
        }
        AtomKind::ReorderLayers => {
            let order = payload_ids(&atom.payload, "order")?;
            for layer_id in &order {
                match state.layers.get(layer_id) {
                    Some(layer) if layer.is_deleted() => {
                        return Err(tombstone_error("图层", layer_id))
                    }
                    Some(_) => {}
                    None => {
                        return Err(missing_error(
                            "图层",
                            layer_id,
                            state.layers.keys().filter(|id| state.layer_alive(id)),
                        ))
                    }
                }
            }
            let alive: BTreeSet<&String> = state
                .layers
                .values()
                .filter(|l| !l.is_deleted())
                .map(|l| &l.id)
                .collect();
            let listed: BTreeSet<&String> = order.iter().collect();
            if alive != listed {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    "reorder_layers 必须携带完整目标 z 序（存活图层集合不一致）",
                ));
            }
        }
        AtomKind::ReorderObjects => {
            let layer_id = required(atom, "layer_id")?;
            match state.layers.get(layer_id) {
                Some(layer) if layer.is_deleted() => return Err(tombstone_error("图层", layer_id)),
                Some(_) => {}
                None => {
                    return Err(missing_error(
                        "图层",
                        layer_id,
                        state.layers.keys().filter(|id| state.layer_alive(id)),
                    ))
                }
            }
            let order = payload_ids(&atom.payload, "order")?;
            let mut seen: BTreeSet<&String> = BTreeSet::new();
            let mut duplicates: Vec<&String> = Vec::new();
            for id in &order {
                if !seen.insert(id) {
                    duplicates.push(id);
                }
            }
            if !duplicates.is_empty() {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!(
                        "reorder_objects 的 order 含重复对象 id：{}",
                        duplicates
                            .iter()
                            .map(|id| id.as_str())
                            .collect::<Vec<_>>()
                            .join("、")
                    ),
                ));
            }
            let alive: BTreeSet<&String> = state
                .objects
                .values()
                .filter(|object| object.is_alive() && object.layer_id == layer_id)
                .map(|object| &object.id)
                .collect();
            for id in &order {
                match state.objects.get(id) {
                    None => {
                        return Err(missing_error("对象", id, alive.iter().copied()));
                    }
                    Some(object) if object.is_deleted() => {
                        return Err(tombstone_error("对象", id));
                    }
                    Some(object) if object.layer_id != layer_id => {
                        return Err(err(
                            ErrorCode::PreconditionFailed,
                            format!(
                                "对象 {id} 属于图层 {}，不在目标图层 {layer_id} 内",
                                object.layer_id
                            ),
                        ));
                    }
                    Some(_) => {}
                }
            }
            let listed: BTreeSet<&String> = order.iter().collect();
            if alive != listed {
                let missing: Vec<&String> = alive.difference(&listed).copied().collect();
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!(
                        "reorder_objects 必须携带完整目标 z 序（图层 {layer_id}：期望 {} 个对象，实际 {} 个；缺失：{}）",
                        alive.len(),
                        listed.len(),
                        missing
                            .iter()
                            .map(|id| id.as_str())
                            .collect::<Vec<_>>()
                            .join("、")
                    ),
                ));
            }
        }
        AtomKind::CreateSelection => {
            let selection_id = required(atom, "selection_id")?;
            let mode = atom
                .payload
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("new");
            if mode == "new" && state.selection_alive(selection_id) {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!("选区 {selection_id} 已存在（要改它请传 mode=add/subtract/intersect）"),
                ));
            }
        }
        AtomKind::CreateMask => {
            let mask_id = required(atom, "mask_id")?;
            let mode = payload_str(&atom.payload, "mode").unwrap_or("new");
            if mode == "new" && state.mask_alive(mask_id) {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!("蒙版 {mask_id} 已存在"),
                ));
            }
            if mode != "new" && !state.mask_alive(mask_id) {
                return Err(err(
                    ErrorCode::ReferenceNotFound,
                    format!("蒙版 {mask_id} 不存在，mode={mode} 只能修改现有蒙版"),
                ));
            }
        }
        AtomKind::UpdateMask | AtomKind::DeleteMask => {
            required(atom, "mask_id")?;
        }
        AtomKind::UpdateSelection => {
            required(atom, "selection_id")?;
        }
        AtomKind::CreateStyle => {
            let style_id = required(atom, "style_id")?;
            if state.style_alive(style_id) {
                return Err(err(
                    ErrorCode::PreconditionFailed,
                    format!("风格 {style_id} 已存在"),
                ));
            }
        }
        AtomKind::CreateCheckpoint | AtomKind::Checkpoint => {
            if let Some(checkpoint_id) = payload_str(&atom.payload, "checkpoint_id") {
                if state.checkpoints.contains_key(checkpoint_id) {
                    return Err(err(
                        ErrorCode::PreconditionFailed,
                        format!("检查点 {checkpoint_id} 已存在"),
                    ));
                }
            }
        }
        AtomKind::Revert | AtomKind::Reapply => {
            if atom.target_atom().is_none() {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("{} 缺少 target", atom.kind),
                ));
            }
        }
        AtomKind::DeclareHead => {}
        AtomKind::ResizeCanvasBounds
        | AtomKind::ScaleCanvas
        | AtomKind::RotateCanvas
        | AtomKind::FlipCanvas
        | AtomKind::CropCanvas
        | AtomKind::ExtendCanvas => {
            if state.doc_id.is_none() {
                return Err(err(ErrorCode::PreconditionFailed, "几何操作需要先创建文档"));
            }
            let width = payload_u64(&atom.payload, "new_width").unwrap_or(0);
            let height = payload_u64(&atom.payload, "new_height").unwrap_or(0);
            if width < 1 || height < 1 {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "几何操作的新画布尺寸必须 ≥ 1",
                ));
            }
            if width > u64::from(u32::MAX) || height > u64::from(u32::MAX) {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!(
                        "几何操作的新画布尺寸 {width}×{height} 超过 u32 上限 {} \
                         ⇒ 按 u32 截断会得到一个完全不同的尺寸",
                        u32::MAX
                    ),
                ));
            }
            let matrix = atom
                .payload
                .get("affine")
                .and_then(|affine| affine.get("matrix"))
                .and_then(Value::as_array);
            let finite = matrix
                .map(|list| {
                    list.len() == 6
                        && list
                            .iter()
                            .all(|item| item.as_f64().map(f64::is_finite).unwrap_or(false))
                })
                .unwrap_or(false);
            if !finite {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "几何原子的 affine.matrix 必须是 6 个有限数",
                ));
            }
        }
        AtomKind::BakeLayer => {
            let layer_id = required(atom, "layer_id")?;
            if !state.layer_alive(layer_id) {
                return Err(missing_error(
                    "图层",
                    layer_id,
                    state.layers.keys().filter(|id| state.layer_alive(id)),
                ));
            }
            let blob_hash = required(atom, "blob_hash")?;
            if blob_hash.parse::<crate::atom::BlobHash>().is_err() {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("bake_layer blob_hash 非法：{blob_hash}"),
                ));
            }
            if atom
                .payload
                .get("up_to_seq")
                .and_then(Value::as_u64)
                .is_none()
            {
                return Err(err(ErrorCode::InvalidArgument, "bake_layer 缺少 up_to_seq"));
            }
        }
        AtomKind::BakeDocument => {
            if atom
                .payload
                .get("document_up_to_seq")
                .and_then(Value::as_u64)
                .is_none()
            {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "bake_document 缺少 document_up_to_seq",
                ));
            }
            let Some(layers) = atom.payload.get("layers").and_then(Value::as_array) else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "bake_document 缺少 layers 数组",
                ));
            };
            if layers.is_empty() {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "bake_document 的 layers 数组为空（全 no-op 时不产生原子）",
                ));
            }
            for entry in layers {
                let Some(layer_id) = entry.get("layer_id").and_then(Value::as_str) else {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        "bake_document 条目缺少 layer_id",
                    ));
                };
                if !state.layer_alive(layer_id) {
                    return Err(missing_error(
                        "图层",
                        layer_id,
                        state.layers.keys().filter(|id| state.layer_alive(id)),
                    ));
                }
                let Some(blob_hash) = entry.get("blob_hash").and_then(Value::as_str) else {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        "bake_document 条目缺少 blob_hash",
                    ));
                };
                if blob_hash.parse::<crate::atom::BlobHash>().is_err() {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        format!("bake_document blob_hash 非法：{blob_hash}"),
                    ));
                }
                if entry.get("up_to_seq").and_then(Value::as_u64).is_none() {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        "bake_document 条目缺少 up_to_seq",
                    ));
                }
            }
        }
        AtomKind::Tag
        | AtomKind::Comment
        | AtomKind::Suggest
        | AtomKind::AcceptSuggestion
        | AtomKind::RejectSuggestion
        | AtomKind::SetBackground
        | AtomKind::DipInk
        | AtomKind::ApplyAlum => {}
    }
    check_auxiliary_refs(state, atom)
}

fn check_auxiliary_refs(state: &DocumentState, atom: &Atom) -> Result<()> {
    let mut checks: Vec<(&str, &str)> = Vec::new();
    for key in ["style_id", "mask_id", "parent_id"] {
        let is_primary = matches!(
            (atom.kind, key),
            (AtomKind::CreateMask, "mask_id") | (AtomKind::CreateStyle, "style_id")
        );
        if is_primary {
            continue;
        }
        if let Some(id) = payload_str(&atom.payload, key) {
            checks.push((key, id));
        }
    }
    if atom.kind == AtomKind::SetProperty {
        if let (Some(key), Some(value)) = (
            payload_str(&atom.payload, "key"),
            atom.payload.get("value").and_then(Value::as_str),
        ) {
            match key {
                "mask_id" => checks.push(("mask_id", value)),
                "style_id" => checks.push(("style_id", value)),
                "parent_id" => checks.push(("parent_id", value)),
                "layer_id" => checks.push(("layer_id", value)),
                _ => {}
            }
        }
    }
    for (key, id) in checks {
        let alive = match key {
            "style_id" => state.styles.get(id).is_some_and(|s| !s.is_deleted()),
            "mask_id" if atom.kind == AtomKind::UpdateMask => {
                state.masks.get(id).is_some_and(|m| !m.is_deleted())
                    || state.selections.get(id).is_some_and(|s| !s.is_deleted())
            }
            "mask_id" => state.masks.get(id).is_some_and(|m| !m.is_deleted()),
            "parent_id" | "layer_id" => state.layer_alive(id),
            _ => true,
        };
        if !alive {
            let available: Vec<&String> = match key {
                "style_id" => state.styles.keys().collect(),
                "mask_id" => state.masks.keys().collect(),
                _ => state
                    .layers
                    .keys()
                    .filter(|id| state.layer_alive(id))
                    .collect(),
            };
            return Err(missing_error(key, id, available));
        }
    }
    Ok(())
}

/// 应用一个原子（调用方须先通过 [`precondition`]）。
#[allow(clippy::map_entry)]
pub fn apply(state: &mut DocumentState, atom: &Atom) -> Result<()> {
    let blobs: Vec<crate::atom::BlobHash> = atom.all_blob_refs().into_iter().collect();
    match atom.kind {
        AtomKind::SetAnchor => {
            let name = payload_str(&atom.payload, "name").unwrap_or_default();
            state.anchors.insert(
                name.to_owned(),
                crate::state::Anchor {
                    x: payload_f64(&atom.payload, "x").unwrap_or(0.0),
                    y: payload_f64(&atom.payload, "y").unwrap_or(0.0),
                    note: payload_str(&atom.payload, "note").map(str::to_owned),
                },
            );
        }
        AtomKind::DeleteAnchor => {
            let name = payload_str(&atom.payload, "name").unwrap_or_default();
            state.anchors.remove(name);
        }
        AtomKind::CreateDocument => {
            state.doc_id = payload_str(&atom.payload, "doc_id").map(str::to_owned);
            state.width = payload_u64(&atom.payload, "width").unwrap_or(0) as u32;
            state.height = payload_u64(&atom.payload, "height").unwrap_or(0) as u32;
            if let Some(color_space) = payload_str(&atom.payload, "color_space") {
                state.color_space = color_space.to_owned();
            }
            state.background = atom
                .payload
                .get("background")
                .cloned()
                .unwrap_or(Value::Null);
            state.medium = payload_str(&atom.payload, "medium").map(str::to_owned);
            state.style = payload_str(&atom.payload, "style_id").map(str::to_owned);
            let default_layer_id = "layer_default".to_owned();
            state.layers.insert(
                default_layer_id.clone(),
                Layer {
                    id: default_layer_id,
                    name: "图层 1".to_owned(),
                    layer_type: parse_layer_type(None),
                    parent_id: None,
                    z_index: -1,
                    blend_mode: "normal".to_owned(),
                    opacity: 1.0,
                    visible: true,
                    locked: false,
                    alpha_lock: false,
                    clipping_mask: false,
                    mask_id: None,
                    transform: transform_from_payload(&Value::Null),
                    medium: None,
                    style: None,
                    metadata: Value::Null,
                    blobs: Vec::new(),
                    created_by: atom.id.clone(),
                    updated_by: None,
                    deleted_by: None,
                },
            );
        }
        AtomKind::ResizeCanvasBounds
        | AtomKind::ScaleCanvas
        | AtomKind::RotateCanvas
        | AtomKind::FlipCanvas
        | AtomKind::CropCanvas
        | AtomKind::ExtendCanvas => {
            apply_geometry(state, atom)?;
        }
        AtomKind::DipInk | AtomKind::ApplyAlum => {}
        AtomKind::SetBackground => {
            let background = atom.payload.get("background").ok_or_else(|| {
                err(
                    ErrorCode::InvalidArgument,
                    "set_background 缺少 background（应为 {r, g, b, a}）",
                )
            })?;
            state.background = background.clone();
        }
        AtomKind::CreateLayer => {
            let layer_id = required(atom, "layer_id")?.to_owned();
            let z_index = payload_u64(&atom.payload, "z_index")
                .map(|z| z as i64)
                .unwrap_or_else(|| {
                    state
                        .layers
                        .values()
                        .filter(|l| l.deleted_by.is_none())
                        .map(|l| l.z_index + 1)
                        .max()
                        .unwrap_or(0)
                });
            let layer = Layer {
                id: layer_id.clone(),
                name: payload_str(&atom.payload, "name")
                    .unwrap_or(&layer_id)
                    .to_owned(),
                layer_type: parse_layer_type(payload_str(&atom.payload, "type")),
                parent_id: payload_str(&atom.payload, "parent_id").map(str::to_owned),
                z_index,
                blend_mode: payload_str(&atom.payload, "blend_mode")
                    .unwrap_or("normal")
                    .to_owned(),
                opacity: payload_f64(&atom.payload, "opacity").unwrap_or(1.0),
                visible: payload_bool(&atom.payload, "visible").unwrap_or(true),
                locked: payload_bool(&atom.payload, "locked").unwrap_or(false),
                alpha_lock: payload_bool(&atom.payload, "alpha_lock").unwrap_or(false),
                clipping_mask: payload_bool(&atom.payload, "clipping_mask").unwrap_or(false),
                mask_id: payload_str(&atom.payload, "mask_id").map(str::to_owned),
                transform: transform_from_payload(&atom.payload),
                medium: payload_str(&atom.payload, "medium").map(str::to_owned),
                style: payload_str(&atom.payload, "style_id").map(str::to_owned),
                metadata: atom.payload.get("metadata").cloned().unwrap_or(Value::Null),
                blobs: blobs.clone(),
                created_by: atom.id.clone(),
                updated_by: None,
                deleted_by: None,
            };
            state.layers.insert(layer_id, layer);
        }
        AtomKind::CreateObject | AtomKind::ImportImage => {
            let object_id = required(atom, "object_id")?.to_owned();
            let layer_id = required(atom, "layer_id")?.to_owned();
            let object_type = parse_object_type(payload_str(&atom.payload, "type"));
            let object = Object {
                seq: atom.seq,
                id: object_id.clone(),
                layer_id,
                object_type,
                z_index: payload_u64(&atom.payload, "z_index")
                    .map(|z| z as i64)
                    .unwrap_or(0),
                visible: payload_bool(&atom.payload, "visible").unwrap_or(true),
                enabled: payload_bool(&atom.payload, "enabled").unwrap_or(true),
                locked: payload_bool(&atom.payload, "locked").unwrap_or(false),
                metadata: atom.payload.get("metadata").cloned().unwrap_or(Value::Null),
                transform: transform_from_payload(&atom.payload),
                style: payload_str(&atom.payload, "style_id").map(str::to_owned),
                versions: vec![atom.id.clone()],
                current_version: Some(atom.id.clone()),
                created_by: atom.id.clone(),
                deleted_by: None,
                data: object_data(atom.kind, &atom.payload),
                blobs,
            };
            state.objects.insert(object_id, object);
        }
        AtomKind::DrawStroke
        | AtomKind::DrawShape
        | AtomKind::DrawText
        | AtomKind::Fill
        | AtomKind::Erase
        | AtomKind::Retouch
        | AtomKind::Liquify
        | AtomKind::Supersede => {
            let object_id = required(atom, "object_id")?.to_owned();
            if state.objects.contains_key(&object_id) {
                supersede_object(state, atom, &object_id, Some(blobs))?
            } else {
                let layer_id = required(atom, "layer_id")?.to_owned();
                let object_type = object_type_for(atom.kind, payload_str(&atom.payload, "type"));
                let object = Object {
                    seq: atom.seq,
                    id: object_id.clone(),
                    layer_id,
                    object_type,
                    z_index: payload_u64(&atom.payload, "z_index")
                        .map(|z| z as i64)
                        .unwrap_or(0),
                    visible: payload_bool(&atom.payload, "visible").unwrap_or(true),
                    enabled: payload_bool(&atom.payload, "enabled").unwrap_or(true),
                    locked: payload_bool(&atom.payload, "locked").unwrap_or(false),
                    metadata: atom.payload.get("metadata").cloned().unwrap_or(Value::Null),
                    transform: transform_from_payload(&atom.payload),
                    style: payload_str(&atom.payload, "style_id").map(str::to_owned),
                    versions: vec![atom.id.clone()],
                    current_version: Some(atom.id.clone()),
                    created_by: atom.id.clone(),
                    deleted_by: None,
                    data: object_data(atom.kind, &atom.payload),
                    blobs,
                };
                state.objects.insert(object_id, object);
            }
        }
        AtomKind::Move | AtomKind::Transform => {
            let object_id = required(atom, "object_id")?.to_owned();
            supersede_object(state, atom, &object_id, None)?;
            let delta = atom.payload.get("delta").map(|value| {
                (
                    value.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
                    value.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
                )
            });
            let has_transform = atom.payload.get("transform").is_some();
            let transform = transform_from_payload(&atom.payload);
            if let Some(object) = state.objects.get_mut(&object_id) {
                if let Some((dx, dy)) = delta {
                    object.transform.matrix[4] += dx;
                    object.transform.matrix[5] += dy;
                } else if has_transform {
                    object.transform = transform;
                }
            }
        }
        AtomKind::SetProperty => {
            let key = required(atom, "key")?.to_owned();
            let value = atom.payload.get("value").cloned().unwrap_or(Value::Null);
            if let Some(object_id) = payload_str(&atom.payload, "object_id") {
                let object_id = object_id.to_owned();
                supersede_object(state, atom, &object_id, None)?;
                if key == "group_transform" {
                    let is_group = state
                        .objects
                        .get(&object_id)
                        .map(|object| object.object_type == crate::state::ObjectType::Group)
                        .unwrap_or(false);
                    if is_group {
                        let members: Vec<String> = state
                            .objects
                            .get(&object_id)
                            .and_then(|object| object.data.get("members"))
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let (dx, dy) = group_translation(&value).ok_or_else(|| {
                            err(
                                ErrorCode::InvalidArgument,
                                "本片只支持平移形式的组变换 {dx, dy}（一般仿射与嵌套组尚未实现）"
                                    .to_owned(),
                            )
                        })?;
                        for member in &members {
                            if let Some(object) = state.objects.get_mut(member) {
                                object.transform.matrix[4] += dx;
                                object.transform.matrix[5] += dy;
                            }
                        }
                    }
                }
                if key == "sync_policy" {
                    let policy = value.as_str().unwrap_or("all").to_owned();
                    if policy != "all" && policy != "none" {
                        return Err(err(
                            ErrorCode::InvalidArgument,
                            format!(
                                "本片只支持 sync_policy: all 或 none（收到 {policy}）——                                  partial 需要设计 9.3 的依赖图传播"
                            ),
                        ));
                    }
                    let snapshot = if policy == "none" {
                        resolve_master_snapshot(state, &object_id)
                    } else {
                        None
                    };
                    if policy == "none" && snapshot.is_none() {
                        return Err(err(
                            ErrorCode::PreconditionFailed,
                            format!("实例 {object_id} 的 master 当前不可解析，无法快照"),
                        ));
                    }
                    if let Some(object) = state.objects.get_mut(&object_id) {
                        apply_property_to_object(object, &key, &value);
                        match snapshot {
                            Some((data, transform)) => {
                                object.data["snapshot"] = data;
                                object.data["snapshot_transform"] = serde_json::json!({
                                    "matrix": transform.matrix,
                                    "pivot": transform.pivot,
                                });
                            }
                            None => {
                                if let Some(map) = object.data.as_object_mut() {
                                    map.remove("snapshot");
                                    map.remove("snapshot_transform");
                                }
                            }
                        }
                    }
                } else if let Some(object) = state.objects.get_mut(&object_id) {
                    apply_property_to_object(object, &key, &value);
                }
            } else if let Some(layer_id) = payload_str(&atom.payload, "layer_id") {
                let layer_id = layer_id.to_owned();
                if let Some(layer) = state.layers.get_mut(&layer_id) {
                    apply_property_to_layer(layer, &key, &value);
                    layer.updated_by = Some(atom.id.clone());
                }
            }
        }
        AtomKind::ReorderLayers => {
            let order = payload_ids(&atom.payload, "order")?;
            for (index, layer_id) in order.iter().enumerate() {
                if let Some(layer) = state.layers.get_mut(layer_id) {
                    layer.z_index = index as i64;
                    layer.updated_by = Some(atom.id.clone());
                }
            }
        }
        AtomKind::ReorderObjects => {
            let order = payload_ids(&atom.payload, "order")?;
            for (index, object_id) in order.iter().enumerate() {
                if let Some(object) = state.objects.get_mut(object_id) {
                    object.z_index = index as i64;
                }
            }
        }
        AtomKind::Tombstone => {
            if let Some(object_id) = payload_str(&atom.payload, "object_id") {
                if let Some(object) = state.objects.get_mut(object_id) {
                    object.deleted_by = Some(atom.id.clone());
                }
            } else if let Some(layer_id) = payload_str(&atom.payload, "layer_id") {
                tombstone_layer(state, layer_id, &atom.id);
            } else if let Some(selection_id) = payload_str(&atom.payload, "selection_id") {
                if let Some(selection) = state.selections.get_mut(selection_id) {
                    selection.deleted_by = Some(atom.id.clone());
                }
            } else if let Some(mask_id) = payload_str(&atom.payload, "mask_id") {
                if let Some(mask) = state.masks.get_mut(mask_id) {
                    mask.deleted_by = Some(atom.id.clone());
                }
            } else if let Some(style_id) = payload_str(&atom.payload, "style_id") {
                if let Some(style) = state.styles.get_mut(style_id) {
                    style.deleted_by = Some(atom.id.clone());
                }
            }
        }
        AtomKind::CreateSelection => {
            let selection_id = required(atom, "selection_id")?.to_owned();
            let selection = parse_selection(atom, selection_id.clone(), blobs)?;
            state.selections.insert(selection_id, selection);
        }

        AtomKind::CreateMask => {
            let mask_id = required(atom, "mask_id")?.to_owned();
            let mask = parse_selection(atom, mask_id.clone(), blobs)?;
            state.masks.insert(mask_id, mask);
        }
        AtomKind::UpdateSelection => {
            let selection_id = required(atom, "selection_id")?.to_owned();
            let Some(sel) = state.selections.get_mut(&selection_id) else {
                return Err(missing_error(
                    "选区",
                    &selection_id,
                    state.selections.keys(),
                ));
            };
            if sel.is_deleted() {
                return Err(tombstone_error("选区", &selection_id));
            }
            if let Some(shape) = atom.payload.get("shape") {
                sel.shape = shape.clone();
            }
            if let Some(feather) = atom.payload.get("feather").and_then(Value::as_f64) {
                sel.feather = feather;
            }
            if let Some(invert) = atom.payload.get("invert").and_then(Value::as_bool) {
                sel.invert = invert;
            }
            for blob in &blobs {
                if !sel.blobs.contains(blob) {
                    sel.blobs.push(blob.clone());
                }
            }
        }
        AtomKind::UpdateMask => {
            let mask_id = required(atom, "mask_id")?.to_owned();
            let mask = if let Some(m) = state.masks.get_mut(&mask_id) {
                m
            } else if let Some(s) = state.selections.get_mut(&mask_id) {
                s
            } else {
                return Err(missing_error("蒙版", &mask_id, state.masks.keys()));
            };
            if mask.is_deleted() {
                return Err(tombstone_error("蒙版", &mask_id));
            }
            let patch = parse_mask_patch(atom.payload.get("patch").unwrap_or(&Value::Null))?;
            if patch.op == MaskPatchOp::ReplaceAll {
                mask.patches.clear();
            }
            for blob in &blobs {
                if !mask.blobs.contains(blob) {
                    mask.blobs.push(blob.clone());
                }
            }
            mask.patches.push(patch);
        }
        AtomKind::DeleteMask => {
            let mask_id = required(atom, "mask_id")?.to_owned();
            let Some(mask) = state.masks.get_mut(&mask_id) else {
                return Err(missing_error("蒙版", &mask_id, state.masks.keys()));
            };
            mask.deleted_by = Some(atom.id.clone());
        }
        AtomKind::CreateStyle => {
            let style_id = required(atom, "style_id")?.to_owned();
            let style = Style {
                id: style_id.clone(),
                name: payload_str(&atom.payload, "name")
                    .unwrap_or(&style_id)
                    .to_owned(),
                category: payload_str(&atom.payload, "category")
                    .unwrap_or("")
                    .to_owned(),
                parent_style: payload_str(&atom.payload, "parent_style").map(str::to_owned),
                brushes: atom.payload.get("brushes").cloned().unwrap_or(Value::Null),
                palette: atom.payload.get("palette").cloned().unwrap_or(Value::Null),
                textures: atom.payload.get("textures").cloned().unwrap_or(Value::Null),
                render_params: atom
                    .payload
                    .get("render_params")
                    .cloned()
                    .unwrap_or(Value::Null),
                seed_policy: atom
                    .payload
                    .get("seed_policy")
                    .cloned()
                    .unwrap_or(Value::Null),
                blobs,
                created_by: atom.id.clone(),
                deleted_by: None,
            };
            state.styles.insert(style_id, style);
        }
        AtomKind::CreateCheckpoint | AtomKind::Checkpoint => {
            let checkpoint_id = payload_str(&atom.payload, "checkpoint_id")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("ckpt_{}", atom.id));
            let anchor_seq = payload_u64(&atom.payload, "anchor_seq").unwrap_or(atom.seq);
            let checkpoint = Checkpoint {
                id: checkpoint_id.clone(),
                name: payload_str(&atom.payload, "name")
                    .unwrap_or(&checkpoint_id)
                    .to_owned(),
                created_by: atom.actor.clone(),
                message: atom.message.clone(),
                anchor_seq,
                snapshot_id: payload_str(&atom.payload, "snapshot_id").map(str::to_owned),
            };
            state.checkpoints.insert(checkpoint_id, checkpoint);
        }
        AtomKind::BakeLayer => {
            let layer_id = required(atom, "layer_id")?.to_owned();
            let blob_hash = required(atom, "blob_hash")?.to_owned();
            let up_to_seq = atom
                .payload
                .get("up_to_seq")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if !state.layers.contains_key(&layer_id) {
                return Err(err(
                    ErrorCode::ReferenceNotFound,
                    format!("图层 {layer_id} 不存在"),
                ));
            }
            let flatten_mask = atom
                .payload
                .get("flatten_mask")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let object_ids: Vec<String> = state
                .objects
                .values()
                .filter(|o| o.layer_id == layer_id && o.is_alive())
                .map(|o| o.id.clone())
                .collect();
            for oid in object_ids {
                state.objects.remove(&oid);
            }
            if flatten_mask {
                if let Some(layer) = state.layers.get_mut(&layer_id) {
                    layer.mask_id = None;
                }
            }
            insert_baked_base_object(state, atom, &layer_id, &blob_hash, up_to_seq, &blobs);
        }
        AtomKind::BakeDocument => {
            let entries = crate::bake::bake_document_entries(atom);
            let mut checked: Vec<(String, Seq, String, bool, crate::atom::BlobHash)> = Vec::new();
            for (layer_id, up_to_seq, blob_hash, flatten_mask) in entries {
                if !state.layers.contains_key(&layer_id) {
                    return Err(err(
                        ErrorCode::ReferenceNotFound,
                        format!("图层 {layer_id} 不存在"),
                    ));
                }
                let Ok(hash) = blob_hash.parse::<crate::atom::BlobHash>() else {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        format!("bake_document blob_hash 非法：{blob_hash}"),
                    ));
                };
                checked.push((layer_id, up_to_seq, blob_hash, flatten_mask, hash));
            }
            let mut target_layers = std::collections::HashSet::with_capacity(checked.len());
            let mut all_unique = true;
            for (layer_id, _, _, _, _) in &checked {
                if !target_layers.insert(layer_id.as_str()) {
                    all_unique = false;
                    break;
                }
            }
            if all_unique {
                state
                    .objects
                    .retain(|_, o| !(o.is_alive() && target_layers.contains(o.layer_id.as_str())));
                for (layer_id, up_to_seq, blob_hash, flatten_mask, hash) in checked {
                    if flatten_mask {
                        if let Some(layer) = state.layers.get_mut(&layer_id) {
                            layer.mask_id = None;
                        }
                    }
                    insert_baked_base_object(
                        state,
                        atom,
                        &layer_id,
                        &blob_hash,
                        up_to_seq,
                        &[hash],
                    );
                }
            } else {
                for (layer_id, up_to_seq, blob_hash, flatten_mask, hash) in checked {
                    state
                        .objects
                        .retain(|_, o| !(o.layer_id == layer_id && o.is_alive()));
                    if flatten_mask {
                        if let Some(layer) = state.layers.get_mut(&layer_id) {
                            layer.mask_id = None;
                        }
                    }
                    insert_baked_base_object(
                        state,
                        atom,
                        &layer_id,
                        &blob_hash,
                        up_to_seq,
                        &[hash],
                    );
                }
            }
        }
        AtomKind::DeclareHead => {
            state.declare_head = Some(DeclareHead {
                atom_id: atom.id.clone(),
                seq: atom.seq,
                base: parse_head_base(&atom.payload)?,
                reason: payload_str(&atom.payload, "reason").map(str::to_owned),
            });
        }
        AtomKind::Revert | AtomKind::Reapply | AtomKind::Tag => {}
        AtomKind::Comment
        | AtomKind::Suggest
        | AtomKind::AcceptSuggestion
        | AtomKind::RejectSuggestion => {}
    }
    Ok(())
}

fn insert_baked_base_object(
    state: &mut DocumentState,
    atom: &Atom,
    layer_id: &str,
    blob_hash: &str,
    up_to_seq: Seq,
    blobs: &[crate::atom::BlobHash],
) {
    let baked_id = format!("baked:{layer_id}");
    let data = serde_json::json!({
        "baked_base": true,
        "blob_hash": blob_hash,
        "bake_seq": atom.seq,
        "source_up_to_seq": up_to_seq,
        "width": state.width,
        "height": state.height,
    });
    let object = Object {
        seq: atom.seq,
        id: baked_id,
        layer_id: layer_id.to_owned(),
        object_type: ObjectType::RasterPatch,
        z_index: 0,
        visible: true,
        enabled: true,
        locked: false,
        metadata: Value::Null,
        transform: transform_from_payload(&Value::Null),
        style: None,
        versions: vec![atom.id.clone()],
        current_version: Some(atom.id.clone()),
        created_by: atom.id.clone(),
        deleted_by: None,
        data,
        blobs: blobs.to_vec(),
    };
    state.objects.insert(object.id.clone(), object);
}

/// 解析 `declare_head` 的 base 引用。
pub fn parse_head_base(payload: &Value) -> Result<HeadBase> {
    if let Some(base) = payload.get("base") {
        let kind = base.get("type").and_then(Value::as_str);
        let id = base.get("id").and_then(Value::as_str);
        if let (Some(kind), Some(id)) = (kind, id) {
            return match kind {
                "atom" | "declare_head" => Ok(HeadBase::Atom(id.to_owned())),
                "checkpoint" => Ok(HeadBase::Checkpoint(id.to_owned())),
                other => Err(err(
                    ErrorCode::InvalidArgument,
                    format!("未知的 declare_head.base.type: {other}"),
                )),
            };
        }
    }
    if let Some(atom_id) = payload_str(payload, "base_atom_id") {
        return Ok(HeadBase::Atom(atom_id.to_owned()));
    }
    if let Some(checkpoint_id) = payload_str(payload, "checkpoint_id") {
        return Ok(HeadBase::Checkpoint(checkpoint_id.to_owned()));
    }
    Err(err(
        ErrorCode::InvalidArgument,
        "declare_head 缺少 base（形如 {type, id}）",
    ))
}

fn parse_layer_type(value: Option<&str>) -> LayerType {
    match value {
        Some("vector") => LayerType::Vector,
        Some("layer_group") => LayerType::LayerGroup,
        Some("mask") => LayerType::Mask,
        _ => LayerType::Raster,
    }
}

fn parse_object_type(value: Option<&str>) -> ObjectType {
    match value {
        Some("shape") => ObjectType::Shape,
        Some("text") => ObjectType::Text,
        Some("adjustment") => ObjectType::Adjustment,
        Some("filter") => ObjectType::Filter,
        Some("raster_patch") => ObjectType::RasterPatch,
        Some("retouch") => ObjectType::Retouch,
        Some("liquify") => ObjectType::Liquify,
        Some("instance") => ObjectType::Instance,
        Some("group") => ObjectType::Group,
        Some("path") => ObjectType::Path,
        _ => ObjectType::Stroke,
    }
}

fn object_type_for(kind: AtomKind, declared: Option<&str>) -> ObjectType {
    match kind {
        AtomKind::DrawShape => ObjectType::Shape,
        AtomKind::DrawText => ObjectType::Text,
        AtomKind::Retouch => ObjectType::Retouch,
        AtomKind::Erase => ObjectType::Retouch,
        AtomKind::Liquify => ObjectType::Liquify,
        _ => parse_object_type(declared),
    }
}

pub(crate) fn object_data(kind: AtomKind, payload: &Value) -> Value {
    let mut data = payload
        .get("data")
        .cloned()
        .unwrap_or_else(|| payload.clone());
    if kind == AtomKind::Erase {
        if let Some(object) = data.as_object_mut() {
            object
                .entry("retouch_type".to_owned())
                .or_insert_with(|| Value::String("erase".to_owned()));
        }
    }
    data
}

fn resolve_master_snapshot(
    state: &DocumentState,
    instance_id: &str,
) -> Option<(Value, crate::state::Transform)> {
    fn compose(
        outer: &crate::state::Transform,
        inner: &crate::state::Transform,
    ) -> crate::state::Transform {
        let a = outer.flatten();
        let b = inner.flatten();
        let mut matrix = [0.0f64; 6];
        matrix[0] = a[0] * b[0] + a[2] * b[1];
        matrix[1] = a[1] * b[0] + a[3] * b[1];
        matrix[2] = a[0] * b[2] + a[2] * b[3];
        matrix[3] = a[1] * b[2] + a[3] * b[3];
        matrix[4] = a[0] * b[4] + a[2] * b[5] + a[4];
        matrix[5] = a[1] * b[4] + a[3] * b[5] + a[5];
        crate::state::Transform {
            matrix,
            pivot: [0.0, 0.0],
        }
    }
    let instance = state.objects.get(instance_id)?;
    let mut composed = instance.transform;
    let mut cursor = instance.clone();
    for _ in 0..64 {
        let master_ref = cursor.data.get("master_ref")?;
        let master_id = master_ref.get("object_id").and_then(Value::as_str)?;
        if let Some(local) = master_ref.get("local_transform") {
            let local = transform_from_payload(&serde_json::json!({ "transform": local }));
            composed = compose(&local, &composed);
        }
        let master = state.objects.get(master_id)?;
        if master.is_deleted() {
            return None;
        }
        if master.object_type == crate::state::ObjectType::Instance {
            composed = compose(&master.transform, &composed);
            cursor = master.clone();
            continue;
        }
        return Some((master.data.clone(), compose(&master.transform, &composed)));
    }
    None
}

pub(crate) fn check_instance_cycle(
    state: &DocumentState,
    object_id: &str,
    master: &str,
) -> Result<()> {
    let mut cursor = master.to_owned();
    let mut visited = std::collections::BTreeSet::new();
    loop {
        if cursor == object_id {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("循环引用：实例 {object_id} 通过 {master} 回到了自己"),
            ));
        }
        if !visited.insert(cursor.clone()) {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("循环引用：{master} 所在的 master 链已经成环"),
            ));
        }
        if visited.len() > 64 {
            return Err(err(
                ErrorCode::InvalidArgument,
                "master 链过深（超过 64 层）—— 疑似循环引用".to_owned(),
            ));
        }
        match state.objects.get(&cursor) {
            Some(object) if object.object_type == crate::state::ObjectType::Instance => {
                let Some(next) = object
                    .data
                    .get("master_ref")
                    .and_then(|master_ref| master_ref.get("object_id"))
                    .and_then(Value::as_str)
                else {
                    break;
                };
                cursor = next.to_owned();
            }
            _ => break,
        }
    }
    Ok(())
}

pub(crate) fn check_layer_parent_cycle(
    state: &DocumentState,
    layer_id: &str,
    parent_id: &str,
) -> Result<()> {
    let mut cursor = parent_id.to_owned();
    let mut visited = std::collections::BTreeSet::new();
    loop {
        if cursor == layer_id {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("图层父链成环：{layer_id} 以 {parent_id} 为父层时会回到自己"),
            ));
        }
        if !visited.insert(cursor.clone()) {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("图层父链成环：{parent_id} 所在的父链已经成环"),
            ));
        }
        if visited.len() > 64 {
            return Err(err(
                ErrorCode::InvalidArgument,
                "图层父链过深（超过 64 层）—— 疑似成环".to_owned(),
            ));
        }
        match state
            .layers
            .get(&cursor)
            .and_then(|layer| layer.parent_id.clone())
        {
            Some(next) => cursor = next,
            None => break,
        }
    }
    Ok(())
}
fn group_translation(value: &Value) -> Option<(f64, f64)> {
    let dx = value.get("dx").and_then(Value::as_f64)?;
    let dy = value.get("dy").and_then(Value::as_f64)?;
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    Some((dx, dy))
}

fn apply_geometry(state: &mut DocumentState, atom: &Atom) -> Result<()> {
    use crate::geometry::*;
    let affine = transform_from_affine_payload(&atom.payload);
    let flat = flatten_transform(&affine);
    let new_width = payload_u64(&atom.payload, "new_width").unwrap_or(0);
    let new_height = payload_u64(&atom.payload, "new_height").unwrap_or(0);
    let (Ok(new_width), Ok(new_height)) = (u32::try_from(new_width), u32::try_from(new_height))
    else {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!(
                "几何操作的新画布尺寸 {new_width}×{new_height} 超过 u32 上限 {}",
                u32::MAX
            ),
        ));
    };
    if new_width < 1 || new_height < 1 {
        return Err(err(
            ErrorCode::InvalidArgument,
            "几何操作的新画布尺寸必须 ≥ 1",
        ));
    }
    let is_translation = translation_of_flat(&flat);
    let is_identity = is_identity_flat(&flat);
    if !is_identity && is_translation.is_none() {
        let patches_map = atom.payload.get("mask_patches");
        for (table, table_name) in [(&state.selections, "选区"), (&state.masks, "蒙版")] {
            for (id, selection) in table.iter() {
                if selection.is_deleted() || selection.patches.is_empty() {
                    continue;
                }
                let Some(list) = patches_map.and_then(|map| map.get(id)) else {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        format!(
                            "几何原子缺少{table_name} {id} 的重采样 patch（位图蒙版在缩放/旋转/翻转下必须由工具层重采样后随原子提交）"
                        ),
                    ));
                };
                parse_mask_patches(list)
                    .map_err(|reason| err(ErrorCode::InvalidArgument, reason))?;
            }
        }
    }
    if !is_identity {
        for object in state.objects.values_mut() {
            if object.is_deleted() {
                continue;
            }
            if object.object_type == crate::state::ObjectType::Instance
                || object.object_type == crate::state::ObjectType::Group
            {
                continue;
            }
            let old_flat = flatten_transform(&object.transform);
            let composed = compose_flat(&flat, &old_flat);
            object.transform = crate::state::Transform {
                matrix: composed,
                pivot: [0.0, 0.0],
            };
        }
    }
    for anchor in state.anchors.values_mut() {
        let (x, y) = apply_flat(&flat, anchor.x, anchor.y);
        anchor.x = x;
        anchor.y = y;
    }
    for selection in state
        .selections
        .values_mut()
        .chain(state.masks.values_mut())
    {
        if selection.is_deleted() {
            continue;
        }
        if !is_identity {
            transform_shape(&mut selection.shape, &flat);
        }
        if selection.patches.is_empty() || is_identity {
            continue;
        }
        if let Some((dx, dy)) = is_translation {
            if dx.fract() != 0.0 || dy.fract() != 0.0 {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "位图 patch 的平移量必须是整数像素",
                ));
            }
            let (Ok(dx), Ok(dy)) = (i32::try_from(dx as i64), i32::try_from(dy as i64)) else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "位图 patch 的平移量超出整数范围",
                ));
            };
            for patch in selection.patches.iter_mut() {
                patch.bbox[0] += dx;
                patch.bbox[1] += dy;
            }
        } else {
            let list = atom
                .payload
                .get("mask_patches")
                .and_then(|map| map.get(&selection.id))
                .expect("上一步已验过重采样 patch 存在");
            selection.patches = parse_mask_patches(list)
                .map_err(|reason| err(ErrorCode::InvalidArgument, reason))?;
        }
    }
    state.width = new_width;
    state.height = new_height;
    Ok(())
}

pub(crate) fn transform_from_payload(payload: &Value) -> Transform {
    let Some(value) = payload.get("transform") else {
        return Transform::IDENTITY;
    };
    if let Some(matrix) = value.get("matrix").and_then(Value::as_array) {
        if matrix.len() == 6 {
            let mut out = [0.0f64; 6];
            for (slot, item) in out.iter_mut().zip(matrix) {
                *slot = item.as_f64().unwrap_or(0.0);
            }
            let mut pivot = [0.0f64; 2];
            if let Some(p) = value.get("pivot").and_then(Value::as_array) {
                if p.len() == 2 {
                    pivot = [p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)];
                }
            }
            return Transform { matrix: out, pivot };
        }
    }
    Transform::IDENTITY
}

fn parse_selection(
    atom: &Atom,
    id: String,
    blobs: Vec<crate::atom::BlobHash>,
) -> Result<Selection> {
    Ok(Selection {
        id,
        shape: atom.payload.get("shape").cloned().unwrap_or(Value::Null),
        feather: payload_f64(&atom.payload, "feather").unwrap_or(0.0),
        mode: payload_str(&atom.payload, "mode")
            .unwrap_or("new")
            .to_owned(),
        invert: payload_bool(&atom.payload, "invert").unwrap_or(false),
        linked_layer: payload_str(&atom.payload, "linked_layer").map(str::to_owned),
        refined_edges: payload_bool(&atom.payload, "refined_edges").unwrap_or(false),
        blobs,
        patches: match atom.payload.get("patches") {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!(
                        "patches 解析失败 ⇒ 拒绝静默丢弃整条位图增量链（{}）",
                        error
                    )),
                )
                .with_object(atom.id.clone())
            })?,
        },
        created_by: atom.id.clone(),
        deleted_by: None,
    })
}

fn parse_mask_patch(value: &Value) -> Result<MaskPatchMeta> {
    let bad =
        |detail: &str| YanshiError::new(ErrorCode::InvalidArgument, ErrorContext::detail(detail));
    let bbox_array = value
        .get("bbox")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("UpdateMask 的 patch 缺少 bbox（[x, y, w, h]）"))?;
    if bbox_array.len() != 4 {
        return Err(bad("UpdateMask 的 patch.bbox 必须是 4 元组"));
    }
    let mut bbox = [0i32; 4];
    for (i, item) in bbox_array.iter().enumerate() {
        bbox[i] =
            item.as_i64()
                .ok_or_else(|| bad("UpdateMask 的 patch.bbox 元素必须是整数"))? as i32;
    }
    let target_u8 = value
        .get("target_u8")
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| bad("UpdateMask 的 patch 缺少 target_u8（0..255）"))?;
    let op: MaskPatchOp =
        serde_json::from_value(value.get("op").cloned().unwrap_or(Value::Null))
            .map_err(|_| bad("UpdateMask 的 patch.op 非法（lerp_deposit / replace_all）"))?;
    let blob: crate::atom::BlobHash = value
        .get("blob")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("UpdateMask 的 patch 缺少合法 blob 哈希"))?;
    Ok(MaskPatchMeta {
        bbox,
        target_u8,
        op,
        blob,
    })
}

fn supersede_object(
    state: &mut DocumentState,
    atom: &Atom,
    object_id: &str,
    blobs: Option<Vec<crate::atom::BlobHash>>,
) -> Result<()> {
    let Some(object) = state.objects.get_mut(object_id) else {
        return Err(missing_error("对象", object_id, state.objects.keys()));
    };
    if object.is_deleted() {
        return Err(tombstone_error("对象", object_id));
    }
    object.versions.push(atom.id.clone());
    object.current_version = Some(atom.id.clone());
    if atom.payload.get("data").is_some() {
        object.data = object_data(atom.kind, &atom.payload);
    }
    if let Some(layer_id) = payload_str(&atom.payload, "layer_id") {
        object.layer_id = layer_id.to_owned();
    }
    if let Some(z_index) = payload_u64(&atom.payload, "z_index") {
        object.z_index = z_index as i64;
    }
    if let Some(blobs) = blobs {
        object.blobs = blobs;
    }
    Ok(())
}

fn apply_property_to_object(object: &mut Object, key: &str, value: &Value) {
    match key {
        "visible" => {
            if let Some(flag) = value.as_bool() {
                object.visible = flag;
            }
        }
        "enabled" => {
            if let Some(flag) = value.as_bool() {
                object.enabled = flag;
            }
        }
        "locked" => {
            if let Some(flag) = value.as_bool() {
                object.locked = flag;
            }
        }
        "z_index" => object.z_index = value.as_i64().unwrap_or(object.z_index),
        "layer_id" => {
            if let Some(layer_id) = value.as_str() {
                object.layer_id = layer_id.to_owned();
            }
        }
        "type" => {
            if let Some(kind) = value.as_str() {
                object.object_type = parse_object_type(Some(kind));
            }
        }
        "metadata" => object.metadata = value.clone(),
        "transform" => {
            let wrapper = json!({ "transform": value });
            object.transform = transform_from_payload(&wrapper);
        }
        other => {
            if let Some(map) = object.data.as_object_mut() {
                map.insert(other.to_owned(), value.clone());
            } else if let Some(object_map) = as_object_mut(&mut object.metadata) {
                object_map.insert(other.to_owned(), value.clone());
            }
        }
    }
}

fn as_object_mut(value: &mut Value) -> Option<&mut Map<String, Value>> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut()
}

pub(crate) fn apply_property_to_layer(layer: &mut Layer, key: &str, value: &Value) {
    match key {
        "visible" => {
            if let Some(flag) = value.as_bool() {
                layer.visible = flag;
            }
        }
        "locked" => {
            if let Some(flag) = value.as_bool() {
                layer.locked = flag;
            }
        }
        "alpha_lock" => {
            if let Some(flag) = value.as_bool() {
                layer.alpha_lock = flag;
            }
        }
        "clipping_mask" => {
            if let Some(flag) = value.as_bool() {
                layer.clipping_mask = flag;
            }
        }
        "opacity" => layer.opacity = value.as_f64().unwrap_or(layer.opacity),
        "blend_mode" => {
            if let Some(mode) = value.as_str() {
                layer.blend_mode = mode.to_owned();
            }
        }
        "z_index" => layer.z_index = value.as_i64().unwrap_or(layer.z_index),
        "name" => {
            if let Some(name) = value.as_str() {
                layer.name = name.to_owned();
            }
        }
        "parent_id" => layer.parent_id = value.as_str().map(str::to_owned),
        "mask_id" => layer.mask_id = value.as_str().map(str::to_owned),
        "type" => layer.layer_type = parse_layer_type(value.as_str()),
        "metadata" => layer.metadata = value.clone(),
        other => {
            if let Some(map) = as_object_mut(&mut layer.metadata) {
                map.insert(other.to_owned(), value.clone());
            }
        }
    }
}

pub(crate) fn tombstone_layer(state: &mut DocumentState, layer_id: &str, atom_id: &str) {
    let mut targets = vec![layer_id.to_owned()];
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    seen.insert(layer_id.to_owned());
    let mut cursor = 0;
    while cursor < targets.len() {
        let current = targets[cursor].clone();
        cursor += 1;
        for layer in state.layers.values() {
            if layer.parent_id.as_deref() == Some(current.as_str()) && seen.insert(layer.id.clone())
            {
                targets.push(layer.id.clone());
            }
        }
    }
    for target in &targets {
        if let Some(layer) = state.layers.get_mut(target) {
            if layer.deleted_by.is_none() {
                layer.deleted_by = Some(atom_id.to_owned());
            }
        }
    }
    for object in state.objects.values_mut() {
        if object.deleted_by.is_none() && seen.contains(&object.layer_id) {
            object.deleted_by = Some(atom_id.to_owned());
        }
    }
}

pub(crate) fn payload_ids(payload: &Value, key: &str) -> Result<Vec<String>> {
    let Some(array) = payload.get(key).and_then(Value::as_array) else {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!("字段 {key} 必须是 id 数组"),
        ));
    };
    array
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| err(ErrorCode::InvalidArgument, format!("{key} 含非字符串元素")))
        })
        .collect()
}

#[cfg(test)]
#[path = "fold_tests.rs"]
mod fold_tests;
