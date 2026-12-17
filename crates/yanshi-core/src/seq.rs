//! HEAD 指针与 `state@seq` 求值公式（设计文档 5.5）。

use crate::atom::{Atom, AtomId, AtomKind};
use crate::error::{ErrorCode, ErrorContext, Result, YanshiError};
use crate::fold::{
    fold_atoms, EffectiveActions, FoldEngine, FoldResult, FoldWarning, MAX_FOLD_WARNINGS,
};
use crate::ids::{ActorId, ObjectId, Seq, SessionId};
use crate::log::AtomLog;
use crate::state::{DeclareHead, DocumentState, HeadBase, Object};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

/// `state@seq` 的求值结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateAt {
    /// 求值目标 seq。
    pub seq: Seq,
    /// 实际折叠起点（`H_n.seq`；无 declare_head 时为 0）。
    pub origin_seq: Seq,
    /// 折叠后的状态。
    pub state: DocumentState,
    /// 区间内被有效 revert 撤销的原子。
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub suppressed: std::collections::BTreeSet<AtomId>,
    /// 折叠警告（级联失效等）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<FoldWarning>,
}

impl StateAt {
    /// 是否无警告。
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }

    /// 该原子是否被有效 revert 撤销（设计文档 5.3 有效集）。
    pub fn is_suppressed(&self, atom_id: &str) -> bool {
        self.suppressed.contains(atom_id)
    }
}

/// `state@seq` 求值缓存（快照之外的进程内记忆化，避免重复折叠）。
#[derive(Debug, Clone)]
pub struct StateAtCache {
    memo: BTreeMap<Seq, StateAt>,
    order: VecDeque<Seq>,
    max_entries: usize,
    hits: usize,
    misses: usize,
}

impl Default for StateAtCache {
    fn default() -> Self {
        Self::new()
    }
}

impl StateAtCache {
    /// 默认容量（32 个状态）。
    pub const DEFAULT_CAPACITY: usize = 32;

    /// 以默认容量构造空缓存。
    pub fn new() -> Self {
        Self::with_capacity(Self::DEFAULT_CAPACITY)
    }

    /// 指定容量构造空缓存（容量至少为 1）。
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            memo: BTreeMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(1),
            hits: 0,
            misses: 0,
        }
    }

    /// 容量上限。
    pub fn capacity(&self) -> usize {
        self.max_entries
    }

    /// 当前条目数。
    pub fn len(&self) -> usize {
        self.memo.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.memo.is_empty()
    }

    /// 命中次数。
    pub fn hits(&self) -> usize {
        self.hits
    }

    /// 未命中次数。
    pub fn misses(&self) -> usize {
        self.misses
    }

    /// 清空缓存。
    pub fn clear(&mut self) {
        self.memo.clear();
        self.order.clear();
    }

    /// 取某个 seq 的缓存结果。
    pub fn get(&self, seq: Seq) -> Option<&StateAt> {
        self.memo.get(&seq)
    }

    /// 取 `seq < upto` 中**最新**的、求值起点为 `origin` 的缓存结果。
    pub fn newest_before(&self, upto: Seq, origin: Seq) -> Option<&StateAt> {
        self.memo
            .range(..upto)
            .rev()
            .find(|(_, state)| state.origin_seq == origin)
            .map(|(_, state)| state)
    }

    /// 丢弃 `seq ≥ from` 的缓存条目。
    pub fn discard_from(&mut self, from: Seq) {
        if self.memo.is_empty() {
            return;
        }
        let _discarded = self.memo.split_off(&from);
        self.order.retain(|seq| *seq < from);
    }

    /// 写入缓存并执行淘汰。
    pub fn insert(&mut self, value: StateAt) {
        let seq = value.seq;
        if self.memo.insert(seq, value).is_none() {
            self.order.push_back(seq);
        }
        while self.memo.len() > self.max_entries {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.memo.remove(&oldest);
        }
    }
}

/// 计算 `state@seq_n`（设计文档 5.5）。
pub fn state_at(log: &AtomLog, n: Seq, cache: &mut StateAtCache) -> Result<StateAt> {
    if let Some(hit) = cache.memo.get(&n) {
        cache.hits += 1;
        return Ok(hit.clone());
    }
    cache.misses += 1;

    /// 一层 `declare_head` 跳变：把 `state@from` 作为 base，折叠 `(from, upto]`。
    struct Level {
        head: DeclareHead,
        /// 折叠区间上界（含）。
        upto: Seq,
        /// 折叠区间下界（不含），等于该 `declare_head` 的 seq。
        from: Seq,
    }

    let mut levels: Vec<Level> = Vec::new();
    let mut cursor = n;
    let mut cached_tail: Option<StateAt> = None;
    while let Some(head) = log.last_declare_head_upto(cursor) {
        if let Some(hit) = cache.memo.get(&cursor) {
            cache.hits += 1;
            cached_tail = Some(hit.clone());
            break;
        }
        let base_seq = resolve_base_seq(log, head)?;
        if base_seq >= head.seq {
            return Err(YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!(
                    "declare_head {} 的 base seq {} 不早于自身 seq {}",
                    head.id, base_seq, head.seq
                )),
            )
            .with_atom(head.id.clone()));
        }
        levels.push(Level {
            head: declare_head_record(head)?,
            upto: cursor,
            from: head.seq,
        });
        cursor = base_seq;
    }

    let mut warnings: Vec<FoldWarning> = Vec::new();
    let mut suppressed: BTreeSet<AtomId> = BTreeSet::new();

    let mut state = match cached_tail {
        Some(hit) => {
            warnings.extend(hit.warnings);
            truncate_warnings(&mut warnings);
            suppressed.extend(hit.suppressed);
            hit.state
        }
        None if cursor == 0 => DocumentState::empty(),
        None => {
            let slice = log.range_exclusive_inclusive(0, cursor);
            let FoldResult {
                mut state,
                warnings: tail_warnings,
                suppressed: tail_suppressed,
                ..
            } = fold_atoms(DocumentState::empty(), slice);
            state.head_seq = state.head_seq.max(cursor);
            warnings.extend(tail_warnings.iter().cloned());
            truncate_warnings(&mut warnings);
            suppressed.extend(tail_suppressed.iter().cloned());
            cache.insert(StateAt {
                seq: cursor,
                origin_seq: 0,
                state: state.clone(),
                suppressed: tail_suppressed,
                warnings: warnings.clone(),
            });
            state
        }
    };

    for level in levels.iter().rev() {
        state.declare_head = Some(level.head.clone());
        state.head_seq = level.from;
        state.head_atom = Some(level.head.atom_id.clone());

        let slice = log.range_exclusive_inclusive(level.from, level.upto);
        let folded = fold_atoms(state, slice);
        state = folded.state;
        state.head_seq = state.head_seq.max(if slice.is_empty() {
            level.from
        } else {
            level.upto
        });
        warnings.extend(folded.warnings.iter().cloned());
        truncate_warnings(&mut warnings);
        suppressed.extend(folded.suppressed.iter().cloned());

        cache.insert(StateAt {
            seq: level.upto,
            origin_seq: level.from,
            state: state.clone(),
            suppressed: suppressed.clone(),
            warnings: warnings.clone(),
        });
    }

    let origin_seq = levels.first().map(|level| level.from).unwrap_or(0);
    if levels.is_empty() {
        state.head_seq = state.head_seq.max(n);
    }
    let result = StateAt {
        seq: n,
        origin_seq,
        state,
        suppressed,
        warnings,
    };
    cache.insert(result.clone());
    Ok(result)
}

/// 解析 `declare_head` 的 base 对应的 seq。
pub fn resolve_base_seq(log: &AtomLog, head: &Atom) -> Result<Seq> {
    let base =
        crate::fold::parse_head_base(&head.payload).map_err(|e| e.with_atom(head.id.clone()))?;
    match base {
        HeadBase::Atom(atom_id) => {
            let Some(target) = log.get(&atom_id) else {
                return Err(YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!("declare_head 的 base 原子 {atom_id} 不在日志中")),
                )
                .with_atom(head.id.clone()));
            };
            Ok(target.seq)
        }
        HeadBase::Checkpoint(checkpoint_id) => checkpoint_anchor_seq(log, &checkpoint_id, head.seq)
            .ok_or_else(|| {
                YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!("检查点 {checkpoint_id} 不存在")),
                )
                .with_atom(head.id.clone())
            }),
    }
}

/// 在 `seq ≤ upto` 的日志中查找检查点锚定的 seq。
pub fn checkpoint_anchor_seq(log: &AtomLog, checkpoint_id: &str, upto: Seq) -> Option<Seq> {
    log.atoms_upto(upto)
        .iter()
        .rev()
        .filter(|a| matches!(a.kind, AtomKind::CreateCheckpoint | AtomKind::Checkpoint))
        .find(|a| checkpoint_key(a).as_deref() == Some(checkpoint_id))
        .map(|a| crate::atom::payload_u64(&a.payload, "anchor_seq").unwrap_or(a.seq))
}

fn checkpoint_key(atom: &Atom) -> Option<String> {
    match crate::atom::payload_str(&atom.payload, "checkpoint_id") {
        Some(id) => Some(id.to_owned()),
        None => Some(format!("ckpt_{}", atom.id)),
    }
}

fn declare_head_record(head: &Atom) -> Result<DeclareHead> {
    Ok(DeclareHead {
        atom_id: head.id.clone(),
        seq: head.seq,
        base: crate::fold::parse_head_base(&head.payload)
            .map_err(|e| e.with_atom(head.id.clone()))?,
        reason: crate::atom::payload_str(&head.payload, "reason").map(str::to_owned),
    })
}

const RESUME_STRIDE: Seq = 32;
const STRIDE_CAPACITY: usize = 16;
const RESUME_CAPACITY: usize = 32;

/// 还原点阶梯的紧凑状态：对象表通过 `Arc<Object>` 跨还原点结构共享，
/// 避免 `ladder_fold` 沿途反复深拷贝整个 `DocumentState.objects`。
#[derive(Debug, Clone)]
struct StrideState {
    shell: DocumentState,
    objects: BTreeMap<ObjectId, Arc<Object>>,
    seq: Seq,
    origin_seq: Seq,
    suppressed: BTreeSet<AtomId>,
    warnings: Vec<FoldWarning>,
}

impl StrideState {
    fn from_state_at(
        src: &StateAt,
        prev_objects: Option<&BTreeMap<ObjectId, Arc<Object>>>,
    ) -> Self {
        let shell = DocumentState {
            doc_id: src.state.doc_id.clone(),
            width: src.state.width,
            height: src.state.height,
            color_space: src.state.color_space.clone(),
            background: src.state.background.clone(),
            anchors: src.state.anchors.clone(),
            medium: src.state.medium.clone(),
            style: src.state.style.clone(),
            layers: src.state.layers.clone(),
            objects: BTreeMap::new(),
            selections: src.state.selections.clone(),
            masks: src.state.masks.clone(),
            styles: src.state.styles.clone(),
            checkpoints: src.state.checkpoints.clone(),
            head_seq: src.state.head_seq,
            head_atom: src.state.head_atom.clone(),
            declare_head: src.state.declare_head.clone(),
        };
        let mut objects = BTreeMap::new();
        for (id, obj) in &src.state.objects {
            if let Some(prev) = prev_objects.and_then(|m| m.get(id)) {
                if prev.as_ref() == obj {
                    objects.insert(id.clone(), Arc::clone(prev));
                    continue;
                }
            }
            objects.insert(id.clone(), Arc::new(obj.clone()));
        }
        Self {
            shell,
            objects,
            seq: src.seq,
            origin_seq: src.origin_seq,
            suppressed: src.suppressed.clone(),
            warnings: src.warnings.clone(),
        }
    }

    fn from_shell_and_objects(
        state: &mut DocumentState,
        objects: BTreeMap<ObjectId, Arc<Object>>,
        seq: Seq,
        origin_seq: Seq,
        suppressed: BTreeSet<AtomId>,
        warnings: Vec<FoldWarning>,
    ) -> Self {
        let saved = std::mem::take(&mut state.objects);
        let shell = state.clone();
        state.objects = saved;
        Self {
            shell,
            objects,
            seq,
            origin_seq,
            suppressed,
            warnings,
        }
    }

    fn to_state_at(&self) -> StateAt {
        let mut state = self.shell.clone();
        state.objects = self
            .objects
            .iter()
            .map(|(id, obj)| (id.clone(), (**obj).clone()))
            .collect();
        StateAt {
            seq: self.seq,
            origin_seq: self.origin_seq,
            state,
            suppressed: self.suppressed.clone(),
            warnings: self.warnings.clone(),
        }
    }
}

#[derive(Debug, Clone)]
struct TrackedHead {
    seq: Seq,
    origin_seq: Seq,
    warnings: Vec<FoldWarning>,
    /// `fold()` 路径保留的状态本体；`fold_from()` 路径为 `None`。
    state: Option<DocumentState>,
}

enum FoldPlan {
    /// 前推：只折 `(base_seq, n]`。
    Push,
    /// 续折：从还原点折 `(还原点.seq, n]`（装箱：`StateAt` 含完整文档状态，
    Rebase(Box<StateAt>),
}

struct ApplyCtx<'a> {
    log: &'a AtomLog,
    base_seq: Seq,
    origin: Seq,
    base_warnings: Vec<FoldWarning>,
    /// 前推用的状态本体；续折不用它（从还原点重折），此时为 `None`。
    base_state: Option<DocumentState>,
    n: Seq,
    retain: bool,
}

/// 增量折叠器：跨批次复用上一次的状态（设计文档 6.6 客户端/服务端同步增量折叠）。
#[derive(Debug, Clone)]
pub struct IncrementalFolder {
    cache: StateAtCache,
    last: Option<TrackedHead>,
    /// 当前求值起点（`declare_head` 之后的起点；无跳变时为 0）。
    origin: Seq,
    /// 当前起点内已折叠原子的有效动作表。
    actions: EffectiveActions,
    /// 起点**之内**各层累积的撤销集合（`declare_head` 跳变时保留）。
    carry: BTreeSet<AtomId>,
    /// 还原点阶梯（按 seq 升序）：完整求值时按几何级数留点（近 head 密、远处稀），
    stride: VecDeque<(Seq, StrideState)>,
    incremental_steps: usize,
    rebase_steps: usize,
    full_steps: usize,
    replayed_atoms: usize,
    /// 追加路径到达的 head（`fold_append` 记；`fold()` 见它超前于 `last` 时回落完整求值）。
    append_head_seq: Option<Seq>,
    /// 追加路径上各原子新产的折叠警告（`fold()` 完整求值后清空，因其结果已含全部警告）。
    append_warnings: Vec<FoldWarning>,
}

impl Default for IncrementalFolder {
    fn default() -> Self {
        Self {
            cache: StateAtCache::with_capacity(RESUME_CAPACITY),
            last: None,
            origin: 0,
            actions: EffectiveActions::default(),
            carry: BTreeSet::new(),
            stride: VecDeque::new(),
            incremental_steps: 0,
            rebase_steps: 0,
            full_steps: 0,
            replayed_atoms: 0,
            append_head_seq: None,
            append_warnings: Vec::new(),
        }
    }
}

/// [`IncrementalFolder::fold_append`] 的结果：不用 `Result` 是因为不适用时奉还的基座
#[derive(Debug)]
pub enum FoldAppend {
    /// 已追加折叠，含新状态与警告（与通用折叠的 `StateAt` 口径一致）。
    Applied(StateAt),
    /// 不适用，基座原样奉还，调用方回落通用折叠。
    NotApplicable(DocumentState),
}

impl IncrementalFolder {
    /// 空增量折叠器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加折叠（提交热路径用）：调用方把当前文档状态以值传入作基座，折单个刚追加的新原子。
    pub fn fold_append(&mut self, mut base: DocumentState, atom: &Atom) -> FoldAppend {
        if matches!(
            atom.kind,
            AtomKind::Revert | AtomKind::Reapply | AtomKind::DeclareHead
        ) {
            return FoldAppend::NotApplicable(base);
        }
        if atom.seq != base.head_seq.saturating_add(1) {
            return FoldAppend::NotApplicable(base);
        }
        let mut warnings = Vec::new();
        crate::fold::apply_single_atom(&mut base, atom, &mut warnings);
        base.head_seq = base.head_seq.max(atom.seq);
        base.head_atom = Some(atom.id.clone());
        self.append_head_seq = Some(atom.seq);
        self.incremental_steps += 1;
        self.replayed_atoms += 1;
        if !warnings.is_empty() {
            self.append_warnings.extend(warnings);
            if self.append_warnings.len() > MAX_FOLD_WARNINGS {
                let drop = self.append_warnings.len() - MAX_FOLD_WARNINGS;
                self.append_warnings.drain(..drop);
            }
        }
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

    /// 追加折叠（带日志访问，热路径用）：
    /// - 普通顺序原子直接走 [`Self::fold_append`]；
    /// - 针对纯新建对象原子的 `Revert` / `Reapply`，若目标之后无依赖原子修改或引用该对象，
    ///   则原地 `O(1)` 移除或重应用该对象，避免回落 `fold_from` / `full_fold` 全日志重放。
    pub fn fold_append_with_log(
        &mut self,
        log: &AtomLog,
        mut base: DocumentState,
        atom: &Atom,
    ) -> FoldAppend {
        if !matches!(atom.kind, AtomKind::Revert | AtomKind::Reapply) {
            return self.fold_append(base, atom);
        }
        if atom.seq != base.head_seq.saturating_add(1) {
            return FoldAppend::NotApplicable(base);
        }
        let Some(target_id) = atom.target_atom() else {
            return FoldAppend::NotApplicable(base);
        };
        let Some(target) = log.get(target_id) else {
            return FoldAppend::NotApplicable(base);
        };
        if target.seq <= self.origin || target.seq > base.head_seq {
            return FoldAppend::NotApplicable(base);
        }
        if self.carry.contains(target_id) {
            return FoldAppend::NotApplicable(base);
        }
        match target.kind {
            AtomKind::Move => {
                return self.fold_append_revert_reapply_move(log, base, atom, target);
            }
            AtomKind::Transform => {
                return self.fold_append_revert_reapply_transform(log, base, atom, target);
            }
            AtomKind::Tombstone if target.object_id().is_some() => {
                return self.fold_append_revert_reapply_object_tombstone(log, base, atom, target);
            }
            AtomKind::Tombstone if target.layer_id().is_some() => {
                return self.fold_append_revert_reapply_layer_tombstone(log, base, atom, target);
            }
            AtomKind::Tombstone
                if target
                    .payload
                    .get("selection_id")
                    .and_then(serde_json::Value::as_str)
                    .is_some() =>
            {
                return self
                    .fold_append_revert_reapply_selection_tombstone(log, base, atom, target);
            }
            AtomKind::Tombstone
                if target
                    .payload
                    .get("mask_id")
                    .and_then(serde_json::Value::as_str)
                    .is_some() =>
            {
                return self.fold_append_revert_reapply_delete_mask(log, base, atom, target);
            }
            AtomKind::CreateSelection => {
                return self.fold_append_revert_reapply_create_selection(log, base, atom, target);
            }
            AtomKind::UpdateSelection => {
                return self.fold_append_revert_reapply_update_selection(log, base, atom, target);
            }
            AtomKind::CreateMask => {
                return self.fold_append_revert_reapply_create_mask(log, base, atom, target);
            }
            AtomKind::UpdateMask => {
                return self.fold_append_revert_reapply_update_mask(log, base, atom, target);
            }
            AtomKind::DeleteMask => {
                return self.fold_append_revert_reapply_delete_mask(log, base, atom, target);
            }
            AtomKind::Tombstone
                if target
                    .payload
                    .get("style_id")
                    .and_then(serde_json::Value::as_str)
                    .is_some() =>
            {
                return self.fold_append_revert_reapply_style_tombstone(log, base, atom, target);
            }
            AtomKind::CreateStyle => {
                return self.fold_append_revert_reapply_create_style(log, base, atom, target);
            }
            AtomKind::SetAnchor => {
                return self.fold_append_revert_reapply_set_anchor(log, base, atom, target);
            }
            AtomKind::DeleteAnchor => {
                return self.fold_append_revert_reapply_delete_anchor(log, base, atom, target);
            }
            AtomKind::CreateCheckpoint | AtomKind::Checkpoint => {
                return self.fold_append_revert_reapply_checkpoint(log, base, atom, target);
            }
            AtomKind::Tag
            | AtomKind::Comment
            | AtomKind::Suggest
            | AtomKind::AcceptSuggestion
            | AtomKind::RejectSuggestion
            | AtomKind::DipInk
            | AtomKind::ApplyAlum => {
                return self.fold_append_revert_reapply_noop_metadata(log, base, atom, target);
            }
            AtomKind::SetProperty => {
                return self.fold_append_revert_reapply_set_property(log, base, atom, target);
            }
            AtomKind::SetBackground => {
                return self.fold_append_revert_reapply_set_background(log, base, atom, target);
            }
            AtomKind::ReorderLayers => {
                return self.fold_append_revert_reapply_reorder_layers(log, base, atom, target);
            }
            AtomKind::ReorderObjects => {
                return self.fold_append_revert_reapply_reorder_objects(log, base, atom, target);
            }
            AtomKind::CreateLayer => {
                return self.fold_append_revert_reapply_create_layer(log, base, atom, target);
            }
            AtomKind::Supersede => {
                return self.fold_append_revert_reapply_supersede(log, base, atom, target);
            }
            _ => {}
        }
        if !is_simple_object_create(target.kind) {
            return FoldAppend::NotApplicable(base);
        }
        let (Some(object_id), Some(layer_id)) = (target.object_id(), target.layer_id()) else {
            return FoldAppend::NotApplicable(base);
        };

        let was_suppressed = self.actions.suppressed().contains(target_id);
        let will_suppress = atom.kind == AtomKind::Revert;

        if was_suppressed != will_suppress {
            // 校验 (target.seq, base.head_seq] 之间没有影响或依赖 object_id 的原子。
            let after = log.range_exclusive_inclusive(target.seq, base.head_seq);
            for later in after {
                if Self::is_revert_blocking_later_atom(later.kind) {
                    return FoldAppend::NotApplicable(base);
                }
                if later.object_id() == Some(object_id) {
                    return FoldAppend::NotApplicable(base);
                }
                if later.kind == AtomKind::Tombstone
                    && later.object_id().is_none()
                    && later.layer_id() == Some(layer_id)
                {
                    return FoldAppend::NotApplicable(base);
                }
                if later.kind == AtomKind::CreateObject
                    && matches!(
                        later.payload.get("type").and_then(|v| v.as_str()),
                        Some("instance" | "group")
                    )
                {
                    return FoldAppend::NotApplicable(base);
                }
                if later.kind == AtomKind::SetProperty
                    && matches!(
                        later.payload.get("key").and_then(|v| v.as_str()),
                        Some("master_ref" | "members")
                    )
                {
                    return FoldAppend::NotApplicable(base);
                }
            }

            if will_suppress {
                let can_remove = base.objects.get(object_id).is_some_and(|existing| {
                    existing.created_by == target.id
                        && existing.seq == target.seq
                        && existing.versions.len() == 1
                        && existing.deleted_by.is_none()
                });
                if !can_remove {
                    return FoldAppend::NotApplicable(base);
                }
                base.objects.remove(object_id);
            } else {
                if base.objects.contains_key(object_id) {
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

        // 同步折叠器状态：更新有效动作表、失效 target.seq 之后的缓存/还原点。
        self.finish_fast_revert_reapply(log, base, atom, target, was_suppressed != will_suppress)
    }

    /// 零拷贝段提交（热路径）：调用方已在校验循环中把 `(base_seq, n]` 区间内不含
    /// `Revert`/`Reapply`/`DeclareHead` 的原子逐条 `apply_single_atom` 进 `state`，
    /// 此处直接接管终态并同步折叠器记账，避免整份 `DocumentState` 克隆与二次折叠。
    pub fn commit_preapplied(
        &mut self,
        log: &AtomLog,
        base_seq: Seq,
        mut state: DocumentState,
        warnings: Vec<FoldWarning>,
        n: Seq,
    ) -> Result<StateAt> {
        let Some(head) = self.last.take() else {
            return self.full_fold(log, n, false);
        };
        let effective_seq = self
            .append_head_seq
            .map_or(head.seq, |appended| appended.max(head.seq));
        if effective_seq != base_seq
            || head.origin_seq != state.eval_origin_seq()
            || effective_seq > n
        {
            self.last = Some(head);
            return self.full_fold(log, n, false);
        }
        let slice = log.range_exclusive_inclusive(base_seq, n);
        if slice.iter().any(|atom| {
            matches!(
                atom.kind,
                AtomKind::Revert | AtomKind::Reapply | AtomKind::DeclareHead
            )
        }) {
            self.last = Some(head);
            return self.full_fold(log, n, false);
        }
        let origin = head.origin_seq;
        let base_warnings = if self.append_warnings.is_empty() {
            head.warnings
        } else {
            chain_warnings(&head.warnings, &self.append_warnings)
        };
        self.append_head_seq = None;
        self.append_warnings.clear();
        state.head_seq = state.head_seq.max(n);
        if let Some(last) = slice.last() {
            state.head_atom = Some(last.id.clone());
        }
        let result = StateAt {
            seq: n,
            origin_seq: origin,
            state,
            suppressed: self.reported_suppressed(),
            warnings: chain_warnings(&base_warnings, &warnings),
        };
        self.incremental_steps += 1;
        self.replayed_atoms += slice.len();
        Ok(self.retain_result(result, false))
    }

    /// 折叠到 seq `n`（老路径：折叠器自己保留状态本体）。
    pub fn fold(&mut self, log: &AtomLog, n: Seq) -> Result<StateAt> {
        let Some(head) = self.last.take() else {
            return self.full_fold(log, n, true);
        };
        if head.seq > n {
            self.last = Some(head);
            return self.full_fold(log, n, true);
        }
        let Some(state) = head.state else {
            self.last = Some(head);
            return self.full_fold(log, n, true);
        };
        if head.seq == n {
            let result = StateAt {
                seq: n,
                origin_seq: head.origin_seq,
                state: state.clone(),
                suppressed: self.reported_suppressed(),
                warnings: head.warnings.clone(),
            };
            self.last = Some(TrackedHead {
                seq: head.seq,
                origin_seq: head.origin_seq,
                warnings: head.warnings,
                state: Some(state),
            });
            return Ok(result);
        }
        if let Some(appended) = self.append_head_seq {
            if appended > head.seq {
                self.last = Some(TrackedHead {
                    seq: head.seq,
                    origin_seq: head.origin_seq,
                    warnings: head.warnings,
                    state: Some(state),
                });
                return self.full_fold(log, n, true);
            }
            self.append_head_seq = None;
            self.append_warnings.clear();
        }
        let slice = log.range_exclusive_inclusive(head.seq, n);
        if slice.iter().any(|atom| atom.kind == AtomKind::DeclareHead) {
            self.last = Some(TrackedHead {
                seq: head.seq,
                origin_seq: head.origin_seq,
                warnings: head.warnings,
                state: Some(state),
            });
            return self.full_fold(log, n, true);
        }
        let base_seq = head.seq;
        let origin = head.origin_seq;
        let base_warnings = head.warnings;
        match self.plan_fold(log, base_seq, origin, n) {
            Some(plan) => Ok(self.apply_plan(
                ApplyCtx {
                    log,
                    base_seq,
                    origin,
                    base_warnings,
                    base_state: Some(state),
                    n,
                    retain: true,
                },
                plan,
            )),
            None => self.full_fold(log, n, true),
        }
    }

    /// 折叠到 seq `n`，状态本体由调用方持有、原样交回（热路径）。
    pub fn fold_from(
        &mut self,
        log: &AtomLog,
        base_state: &mut DocumentState,
        n: Seq,
    ) -> Result<StateAt> {
        let Some(head) = self.last.take() else {
            return self.full_fold(log, n, false);
        };
        let effective_seq = self
            .append_head_seq
            .map_or(head.seq, |appended| appended.max(head.seq));
        if effective_seq != base_state.head_seq
            || head.origin_seq != base_state.eval_origin_seq()
            || effective_seq > n
        {
            self.last = Some(head);
            return self.full_fold(log, n, false);
        }
        let base_warnings = if self.append_warnings.is_empty() {
            head.warnings
        } else {
            chain_warnings(&head.warnings, &self.append_warnings)
        };
        if effective_seq == n {
            self.append_head_seq = None;
            self.append_warnings.clear();
            let result = StateAt {
                seq: n,
                origin_seq: head.origin_seq,
                state: std::mem::take(base_state),
                suppressed: self.reported_suppressed(),
                warnings: base_warnings.clone(),
            };
            self.last = Some(TrackedHead {
                seq: effective_seq,
                origin_seq: head.origin_seq,
                warnings: base_warnings,
                state: None,
            });
            return Ok(result);
        }
        let slice = log.range_exclusive_inclusive(effective_seq, n);
        if slice.iter().any(|atom| atom.kind == AtomKind::DeclareHead) {
            self.last = Some(TrackedHead {
                seq: head.seq,
                origin_seq: head.origin_seq,
                warnings: base_warnings,
                state: head.state,
            });
            return self.full_fold(log, n, false);
        }
        self.append_head_seq = None;
        self.append_warnings.clear();
        let base_seq = effective_seq;
        let origin = head.origin_seq;
        match self.plan_fold(log, base_seq, origin, n) {
            Some(FoldPlan::Push) => Ok(self.apply_plan(
                ApplyCtx {
                    log,
                    base_seq,
                    origin,
                    base_warnings,
                    base_state: Some(std::mem::take(base_state)),
                    n,
                    retain: false,
                },
                FoldPlan::Push,
            )),
            Some(plan) => Ok(self.apply_plan(
                ApplyCtx {
                    log,
                    base_seq,
                    origin,
                    base_warnings,
                    base_state: None,
                    n,
                    retain: false,
                },
                plan,
            )),
            None => self.full_fold(log, n, false),
        }
    }

    /// 快路径记账：只动 `actions`/`cache`/`stride`，不碰状态本体。
    fn plan_fold(&mut self, log: &AtomLog, base_seq: Seq, origin: Seq, n: Seq) -> Option<FoldPlan> {
        let slice = log.range_exclusive_inclusive(base_seq, n);
        let changed = match self.actions.extend(slice, log, origin) {
            Some(changed) => changed,
            None => {
                let rebuilt =
                    EffectiveActions::from_atoms(log.range_exclusive_inclusive(origin, n));
                let changed: Vec<AtomId> = self
                    .actions
                    .suppressed()
                    .symmetric_difference(rebuilt.suppressed())
                    .cloned()
                    .collect();
                self.actions = rebuilt;
                changed
            }
        };

        if let Some(flip) = changed
            .iter()
            .filter_map(|id| log.get(id).map(|atom| atom.seq))
            .min()
        {
            self.cache.discard_from(flip);
            self.stride.retain(|(seq, _)| *seq < flip);
        }

        let earliest = changed
            .iter()
            .filter_map(|id| log.get(id).map(|atom| (atom.seq, atom.kind)))
            .filter(|(seq, kind)| *seq <= base_seq && affects_fold(*kind))
            .map(|(seq, _)| seq)
            .min();

        let Some(earliest) = earliest else {
            return Some(FoldPlan::Push);
        };

        let base = self.resume_before(earliest, origin)?;
        Some(FoldPlan::Rebase(Box::new(base)))
    }

    /// 执行前推／续折，把结果记进跟踪头并返回。
    fn apply_plan(&mut self, ctx: ApplyCtx<'_>, plan: FoldPlan) -> StateAt {
        match plan {
            FoldPlan::Push => {
                let state = ctx.base_state.expect("前推必须有调用方交回的状态本体");
                let slice = ctx.log.range_exclusive_inclusive(ctx.base_seq, ctx.n);
                let folded = fold_atoms(state, slice);
                let mut state = folded.state;
                state.head_seq = state.head_seq.max(ctx.n);
                let result = StateAt {
                    seq: ctx.n,
                    origin_seq: ctx.origin,
                    state,
                    suppressed: self.reported_suppressed(),
                    warnings: chain_warnings(&ctx.base_warnings, &folded.warnings),
                };
                self.incremental_steps += 1;
                self.replayed_atoms += slice.len();
                self.retain_result(result, ctx.retain)
            }
            FoldPlan::Rebase(point) => {
                let point = *point;
                let head = ctx.log.range_exclusive_inclusive(point.seq, ctx.n);
                let StateAt {
                    state: point_state,
                    warnings: point_warnings,
                    ..
                } = point;
                let folded = fold_atoms(point_state, head);
                let mut state = folded.state;
                state.head_seq = state.head_seq.max(ctx.n);
                let result = StateAt {
                    seq: ctx.n,
                    origin_seq: ctx.origin,
                    state,
                    suppressed: self.reported_suppressed(),
                    warnings: chain_warnings(&point_warnings, &folded.warnings),
                };
                self.incremental_steps += 1;
                self.rebase_steps += 1;
                self.replayed_atoms += head.len();
                self.retain_result(result, ctx.retain)
            }
        }
    }

    /// 记录一次求值结果：更新跟踪头与还原点阶梯。
    fn retain_result(&mut self, result: StateAt, retain: bool) -> StateAt {
        if result.seq % RESUME_STRIDE == 0 {
            let prev_objects = self.stride.back().map(|(_, s)| &s.objects);
            let entry = StrideState::from_state_at(&result, prev_objects);
            self.stride.push_back((result.seq, entry));
            while self.stride.len() > STRIDE_CAPACITY {
                self.stride.pop_front();
            }
        }
        self.last = Some(TrackedHead {
            seq: result.seq,
            origin_seq: result.origin_seq,
            warnings: result.warnings.clone(),
            state: if retain {
                Some(result.state.clone())
            } else {
                None
            },
        });
        result
    }

    /// 折叠到当前 head。
    pub fn fold_head(&mut self, log: &AtomLog) -> Result<StateAt> {
        self.fold(log, log.head_seq())
    }

    /// 增量前推次数（含续折；即"没有从求值起点重来"的次数）。
    pub fn incremental_steps(&self) -> usize {
        self.incremental_steps
    }

    /// 其中**续折**的次数（撤销旧原子而改用还原点续折）。
    pub fn rebase_steps(&self) -> usize {
        self.rebase_steps
    }

    /// 完整求值次数。
    pub fn full_steps(&self) -> usize {
        self.full_steps
    }

    /// 累计实际折叠过的原子数（可观测性：完整求值按 `n` 计）。
    pub fn replayed_atoms(&self) -> usize {
        self.replayed_atoms
    }

    /// `state@seq` 记忆化缓存。
    pub fn cache(&self) -> &StateAtCache {
        &self.cache
    }

    /// 对外报告的撤销集合（起点内各层 + 当前起点里的有效集）。
    fn reported_suppressed(&self) -> BTreeSet<AtomId> {
        let mut suppressed = self.carry.clone();
        suppressed.extend(self.actions.suppressed().iter().cloned());
        suppressed
    }

    /// 取 `seq < upto` 中最新的还原点：先看逐 seq 的缓存，再看步长采样的常驻点。
    fn resume_before(&self, upto: Seq, origin: Seq) -> Option<StateAt> {
        let from_cache = self.cache.newest_before(upto, origin).cloned();
        let from_stride = self
            .stride
            .iter()
            .rev()
            .find(|(seq, state)| *seq < upto && state.origin_seq == origin)
            .map(|(_, state)| state.to_state_at());
        match (from_cache, from_stride) {
            (Some(a), Some(b)) => Some(if a.seq >= b.seq { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// 完整求值（与 [`FoldEngine::fold`] 同一条路），并重建有效集记账。
    fn full_fold(&mut self, log: &AtomLog, n: Seq, retain: bool) -> Result<StateAt> {
        self.actions = EffectiveActions::from_atoms(log.atoms_upto(n));
        let span = log.range_exclusive_inclusive(0, n);
        let result = if span.iter().any(|atom| atom.kind == AtomKind::DeclareHead) {
            let result = state_at(log, n, &mut self.cache)?;
            if result.origin_seq != self.origin {
                self.stride.clear();
                self.origin = result.origin_seq;
            }
            self.actions =
                EffectiveActions::from_atoms(log.range_exclusive_inclusive(result.origin_seq, n));
            result
        } else {
            if self.origin != 0 {
                self.stride.clear();
                self.origin = 0;
            }
            self.ladder_fold(log, n)
        };
        self.carry = result
            .suppressed
            .difference(self.actions.suppressed())
            .cloned()
            .collect();
        self.full_steps += 1;
        self.replayed_atoms += n as usize;
        let result = self.retain_result(result, retain);
        if result.seq >= self.append_head_seq.unwrap_or(0) {
            self.append_head_seq = None;
            self.append_warnings.clear();
        }
        Ok(result)
    }

    /// 从空白折 `(0, n]`，沿途在几何级数的 seq 上留还原点。
    fn ladder_fold(&mut self, log: &AtomLog, n: Seq) -> StateAt {
        let mut points: Vec<Seq> = Vec::new();
        let mut distance = RESUME_STRIDE;
        while points.len() < STRIDE_CAPACITY && distance < n {
            points.push(n - distance);
            distance *= 2;
        }
        points.reverse();
        let mut next_point = 0usize;

        let skip = self.actions.suppressed().clone();
        let has_skip = !skip.is_empty();
        let mut state = DocumentState::empty();
        let mut warnings: Vec<FoldWarning> = Vec::new();
        let mut ladder: Vec<(Seq, StrideState)> = Vec::with_capacity(points.len());
        let mut seen: BTreeSet<AtomId> = BTreeSet::new();

        let track_ladder = !points.is_empty();
        let mut shared_objects: BTreeMap<ObjectId, Arc<Object>> = BTreeMap::new();
        let mut dirty_objects: HashSet<ObjectId> = HashSet::new();
        let mut all_dirty = false;

        for atom in log.atoms_upto(n) {
            if has_skip && skip.contains(&atom.id) {
                seen.insert(atom.id.clone());
            } else {
                crate::fold::apply_single_atom(&mut state, atom, &mut warnings);
                truncate_warnings(&mut warnings);
                if track_ladder && !all_dirty {
                    match atom.kind {
                        AtomKind::CreateObject
                        | AtomKind::ImportImage
                        | AtomKind::DrawStroke
                        | AtomKind::DrawShape
                        | AtomKind::DrawText
                        | AtomKind::Fill
                        | AtomKind::Erase
                        | AtomKind::Retouch
                        | AtomKind::Liquify
                        | AtomKind::Move
                        | AtomKind::Transform
                        | AtomKind::Supersede
                        | AtomKind::Tombstone => {
                            if let Some(oid) =
                                atom.payload.get("object_id").and_then(|v| v.as_str())
                            {
                                dirty_objects.insert(oid.to_owned());
                            } else {
                                all_dirty = true;
                            }
                        }
                        AtomKind::CreateDocument
                        | AtomKind::CreateLayer
                        | AtomKind::SetAnchor
                        | AtomKind::DeleteAnchor
                        | AtomKind::CreateSelection
                        | AtomKind::CreateMask
                        | AtomKind::UpdateMask
                        | AtomKind::CreateStyle
                        | AtomKind::CreateCheckpoint
                        | AtomKind::ReorderLayers
                        | AtomKind::Revert
                        | AtomKind::Reapply => {}
                        _ => {
                            all_dirty = true;
                        }
                    }
                }
            }
            state.head_seq = state.head_seq.max(atom.seq);
            state.head_atom = Some(atom.id.clone());

            while next_point < points.len() && points[next_point] < atom.seq {
                next_point += 1;
            }
            if next_point < points.len() && points[next_point] == atom.seq {
                if all_dirty {
                    shared_objects.retain(|id, _| state.objects.contains_key(id));
                    for (id, obj) in &state.objects {
                        let unchanged = shared_objects
                            .get(id)
                            .is_some_and(|existing| existing.as_ref() == obj);
                        if !unchanged {
                            shared_objects.insert(id.clone(), Arc::new(obj.clone()));
                        }
                    }
                    dirty_objects.clear();
                    all_dirty = false;
                } else {
                    for id in dirty_objects.drain() {
                        if let Some(obj) = state.objects.get(&id) {
                            shared_objects.insert(id, Arc::new(obj.clone()));
                        } else {
                            shared_objects.remove(&id);
                        }
                    }
                }
                let entry = StrideState::from_shell_and_objects(
                    &mut state,
                    shared_objects.clone(),
                    atom.seq,
                    0,
                    seen.clone(),
                    warnings.clone(),
                );
                ladder.push((atom.seq, entry));
                next_point += 1;
            }
        }
        state.head_seq = state.head_seq.max(n);
        for entry in ladder {
            if !self.stride.iter().any(|(seq, _)| *seq == entry.0) {
                self.stride.push_back(entry);
            }
        }
        self.stride.make_contiguous().sort_by_key(|(seq, _)| *seq);
        while self.stride.len() > STRIDE_CAPACITY {
            self.stride.pop_front();
        }
        StateAt {
            seq: n,
            origin_seq: 0,
            state,
            suppressed: skip,
            warnings,
        }
    }
}

fn is_simple_object_create(kind: AtomKind) -> bool {
    matches!(
        kind,
        AtomKind::CreateObject
            | AtomKind::ImportImage
            | AtomKind::DrawStroke
            | AtomKind::DrawShape
            | AtomKind::DrawText
            | AtomKind::Fill
            | AtomKind::Erase
            | AtomKind::Retouch
            | AtomKind::Liquify
    )
}

fn affects_fold(kind: AtomKind) -> bool {
    !matches!(kind, AtomKind::Revert | AtomKind::Reapply)
}

fn chain_warnings(base: &[FoldWarning], extra: &[FoldWarning]) -> Vec<FoldWarning> {
    let mut warnings = Vec::with_capacity(base.len() + extra.len());
    warnings.extend(base.iter().cloned());
    warnings.extend(extra.iter().cloned());
    truncate_warnings(&mut warnings);
    warnings
}

fn truncate_warnings(warnings: &mut Vec<FoldWarning>) {
    if warnings.len() > MAX_FOLD_WARNINGS {
        warnings.drain(..warnings.len() - MAX_FOLD_WARNINGS);
    }
}

impl FoldEngine {
    /// 折叠整个日志到当前 head（等价于 `state@seq_head`）。
    pub fn fold(&self, log: &AtomLog) -> Result<StateAt> {
        let mut cache = StateAtCache::new();
        state_at(log, log.head_seq(), &mut cache)
    }

    /// 折叠到指定 seq（时间旅行）。
    pub fn fold_upto(&self, log: &AtomLog, n: Seq) -> Result<StateAt> {
        let mut cache = StateAtCache::new();
        state_at(log, n, &mut cache)
    }

    /// 构造 `declare_head` 原子（求值起点跳变，设计文档 5.5）。
    pub fn declare_head_atom(
        &self,
        actor: impl Into<ActorId>,
        session: impl Into<SessionId>,
        base: HeadBase,
        reason: Option<&str>,
    ) -> Atom {
        let base_json = serde_json::to_value(&base).unwrap_or(json!(null));
        let mut payload = json!({ "base": base_json });
        if let Some(reason) = reason {
            payload["reason"] = json!(reason);
        }
        Atom::new(AtomKind::DeclareHead, actor, session, payload)
    }

    /// `revert_to` 通过 `declare_head` 统一实现（设计文档 4.5 / 5.5）。
    pub fn revert_to_atom(
        &self,
        actor: impl Into<ActorId>,
        session: impl Into<SessionId>,
        target_atom: impl Into<AtomId>,
    ) -> Atom {
        self.declare_head_atom(
            actor,
            session,
            HeadBase::Atom(target_atom.into()),
            Some("revert_to"),
        )
    }

    /// `restore_checkpoint` 通过 `declare_head` 统一实现。
    pub fn restore_checkpoint_atom(
        &self,
        actor: impl Into<ActorId>,
        session: impl Into<SessionId>,
        checkpoint_id: impl Into<String>,
    ) -> Atom {
        self.declare_head_atom(
            actor,
            session,
            HeadBase::Checkpoint(checkpoint_id.into()),
            Some("restore_checkpoint"),
        )
    }
}

#[cfg(test)]
#[path = "seq_tests.rs"]
mod seq_tests;

#[path = "seq_revert_aux.rs"]
mod seq_revert_aux;
#[path = "seq_revert_layer_object.rs"]
mod seq_revert_layer_object;
