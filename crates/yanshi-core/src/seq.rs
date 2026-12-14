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
            | AtomKind::RejectSuggestion => {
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
                if later.kind == AtomKind::DeclareHead
                    || crate::bake::is_bake_kind(later.kind)
                    || matches!(
                        later.kind,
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
                {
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
        let _ = self
            .actions
            .extend(std::slice::from_ref(atom), log, self.origin);
        if was_suppressed != will_suppress {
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

    fn fold_append_revert_reapply_move(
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
                if later.kind == AtomKind::DeclareHead
                    || crate::bake::is_bake_kind(later.kind)
                    || matches!(
                        later.kind,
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
                {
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

        let _ = self
            .actions
            .extend(std::slice::from_ref(atom), log, self.origin);
        if was_suppressed != will_suppress {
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

    fn finish_fast_revert_reapply(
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

    fn has_active_object_conflict_after(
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
            if later.kind == AtomKind::DeclareHead
                || crate::bake::is_bake_kind(later.kind)
                || matches!(
                    later.kind,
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
            {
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

    fn fold_append_revert_reapply_transform(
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

    fn fold_append_revert_reapply_set_background(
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

    fn fold_append_revert_reapply_reorder_layers(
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

    fn fold_append_revert_reapply_reorder_objects(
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

    fn fold_append_revert_reapply_layer_tombstone(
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

    fn fold_append_revert_reapply_object_tombstone(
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

    fn fold_append_revert_reapply_create_layer(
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

    fn fold_append_revert_reapply_supersede(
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

    fn fold_append_revert_reapply_set_property(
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

    fn has_active_selection_conflict_after(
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

    fn has_active_mask_conflict_after(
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

    fn replay_selection_before_target(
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

    fn fold_append_revert_reapply_create_selection(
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

    fn fold_append_revert_reapply_update_selection(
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

    fn fold_append_revert_reapply_selection_tombstone(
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

    fn fold_append_revert_reapply_create_mask(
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

    fn fold_append_revert_reapply_update_mask(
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

    fn fold_append_revert_reapply_delete_mask(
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

    fn is_canvas_geometry_kind(kind: AtomKind) -> bool {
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

    fn has_active_anchor_conflict_after(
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

    fn has_active_style_conflict_after(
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

    fn restore_anchor_before_target(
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

    fn fold_append_revert_reapply_set_anchor(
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

    fn fold_append_revert_reapply_delete_anchor(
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

    fn fold_append_revert_reapply_create_style(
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

    fn fold_append_revert_reapply_style_tombstone(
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

    fn fold_append_revert_reapply_checkpoint(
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

    fn fold_append_revert_reapply_noop_metadata(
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
mod tests {
    use super::*;
    use crate::testkit::{generate, ScenarioConfig};
    use serde_json::Value;

    fn atom(kind: AtomKind, id: &str, payload: Value) -> Atom {
        Atom::new(kind, "human:1", "session:a", payload).with_id(id)
    }

    fn push(log: &mut AtomLog, atom: Atom) -> Seq {
        log.append(atom).unwrap().seq()
    }

    fn chain() -> AtomLog {
        let mut log = AtomLog::new();
        push(
            &mut log,
            atom(
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 100, "height": 50}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj",
                json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        log
    }

    #[test]
    fn state_at_cache_discard_from_drops_stale_resume_points() {
        let log = chain();
        let mut cache = StateAtCache::new();
        for n in 1..=3 {
            state_at(&log, n, &mut cache).unwrap();
        }
        assert_eq!(cache.get(2).map(|state| state.seq), Some(2));
        cache.discard_from(2);
        assert!(cache.get(1).is_some(), "seq < from 的条目必须保留");
        assert!(cache.get(2).is_none(), "seq ≥ from 的条目必须作废");
        assert!(cache.get(3).is_none());
        state_at(&log, 3, &mut cache).unwrap();
        assert_eq!(cache.get(3).map(|state| state.seq), Some(3));
        assert!(cache.newest_before(3, 0).is_some());
        assert!(cache.newest_before(1, 0).is_none());
    }

    /// `fold_append` 与通用折叠等价；`Revert` 回落且基座原样奉还；追加超前后的通用折叠
    #[test]
    fn fold_append_matches_fold_and_revert_falls_back() {
        let mut log = AtomLog::new();
        push(
            &mut log,
            atom(
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 100, "height": 50}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1"}),
            ),
        );
        for i in 0..8 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_obj_{i}"),
                    json!({"object_id": format!("obj_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
        }
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super_3",
                json!({"object_id": "obj_3", "data": {"v": 2}}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::Tombstone,
                "a_tomb_5",
                json!({"object_id": "obj_5"}),
            ),
        );
        let mut folder = IncrementalFolder::new();
        let mut state = DocumentState::empty();
        let mut appended: Option<StateAt> = None;
        for atom_in_log in log.atoms() {
            let next = match folder.fold_append(state, atom_in_log) {
                FoldAppend::Applied(next) => next,
                FoldAppend::NotApplicable(_) => panic!(
                    "plain 原子必须走追加路径：kind={:?} seq={}",
                    atom_in_log.kind, atom_in_log.seq
                ),
            };
            state = next.state.clone();
            appended = Some(next);
        }
        let reference = FoldEngine::new().fold(&log).unwrap();
        assert_eq!(
            appended.unwrap(),
            reference,
            "追加路径终态须与完整求值逐字段一致"
        );
        let revert = atom(AtomKind::Revert, "a_rev_1", json!({"target": "a_obj_1"}));
        let before = state.clone();
        match folder.fold_append(state, &revert) {
            FoldAppend::NotApplicable(back) => {
                assert_eq!(back, before, "回落时基座必须原样奉还")
            }
            FoldAppend::Applied(_) => panic!("Revert 必须回落通用折叠"),
        }
        let mut folder2 = IncrementalFolder::new();
        let head_before = folder2.fold_head(&log).unwrap();
        assert_eq!(head_before.state, reference.state);
        let full_before = folder2.full_steps();
        let mut state2 = head_before.state.clone();
        for i in 8..10 {
            let seq = push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_obj_{i}"),
                    json!({"object_id": format!("obj_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
            let added = log.by_seq(seq).unwrap().clone();
            state2 = match folder2.fold_append(state2, &added) {
                FoldAppend::Applied(next) => next.state,
                FoldAppend::NotApplicable(_) => panic!("plain 原子必须走追加路径"),
            };
        }
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_2", json!({"target": "a_obj_1"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_10",
                json!({"object_id": "obj_10", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let via_folder = folder2.fold_head(&log).unwrap();
        let via_engine = FoldEngine::new().fold(&log).unwrap();
        assert_eq!(
            via_folder.state, via_engine.state,
            "追加超前后的通用折叠终态须与完整求值一致"
        );
        assert_eq!(via_folder.seq, via_engine.seq);
        assert!(
            folder2.full_steps() > full_before,
            "守卫必须回落完整求值，不得从陈旧 last 快推"
        );
    }

    /// `state@seq` 的结果**不得依赖缓存里恰好有什么**（缓存是旁路，不是语义）。
    #[test]
    fn state_at_is_independent_of_cache_contents() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj3",
                json!({"object_id": "obj_3", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_early", json!({"target": "a_obj2"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj4",
                json!({"object_id": "obj_4", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let engine = FoldEngine::new();
        push(
            &mut log,
            engine
                .revert_to_atom("human:1", "session:a", "a_obj4")
                .with_id("a_head1"),
        );
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super4",
                json!({"object_id": "obj_4", "data": {"v": 2}}),
            ),
        );
        push(
            &mut log,
            engine
                .revert_to_atom("human:1", "session:a", "a_super4")
                .with_id("a_head2"),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj5",
                json!({"object_id": "obj_5", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_outer", json!({"target": "a_obj5"})),
        );
        let head = log.head_seq();
        assert!(head > 10);

        let fresh = state_at(&log, head, &mut StateAtCache::new()).unwrap();
        assert!(fresh.origin_seq > 0, "这条日志应当有 declare_head 跳变");
        assert_eq!(fresh.suppressed.len(), 2, "尾巴一条 + 最外层一条");

        let mut primed = StateAtCache::new();
        let _ = state_at(&log, head - 1, &mut primed).unwrap();
        let after_prime = state_at(&log, head, &mut primed).unwrap();
        assert!(
            after_prime == fresh,
            "缓存内容改变了 state@seq 的结果：origin {} vs {}，suppressed {} vs {}",
            after_prime.origin_seq,
            fresh.origin_seq,
            after_prime.suppressed.len(),
            fresh.suppressed.len()
        );

        for order in [false, true] {
            let mut cache = StateAtCache::new();
            let ns: Vec<Seq> = if order {
                (1..head).rev().collect()
            } else {
                (1..head).collect()
            };
            for n in ns {
                let _ = state_at(&log, n, &mut cache).unwrap();
            }
            assert!(
                state_at(&log, head, &mut cache).unwrap() == fresh,
                "按 {} 序预热后结果变了",
                if order { "反" } else { "正" }
            );
        }
    }

    #[test]
    fn state_at_head_equals_full_fold() {
        let log = chain();
        let mut cache = StateAtCache::new();
        let at_head = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(at_head.origin_seq, 0);
        assert_eq!(at_head.state.head_seq, 3);
        assert_eq!(at_head.state.doc_id.as_deref(), Some("doc_1"));
        assert!(at_head.state.is_consistent());
    }

    #[test]
    fn state_at_is_stable_and_cached() {
        let log = chain();
        let mut cache = StateAtCache::new();
        let first = state_at(&log, 2, &mut cache).unwrap();
        assert_eq!(first.state.objects.len(), 0);
        assert_eq!(first.state.layers.len(), 2);
        let second = state_at(&log, 2, &mut cache).unwrap();
        assert_eq!(first, second);
        assert_eq!(cache.hits(), 1);
        assert_eq!(cache.misses(), 1);
    }

    #[test]
    fn time_travel_before_and_after_an_edit() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let mut cache = StateAtCache::new();
        let at_3 = state_at(&log, 3, &mut cache).unwrap();
        let at_4 = state_at(&log, 4, &mut cache).unwrap();
        assert_eq!(at_3.state.objects["obj_1"].versions, vec!["a_obj"]);
        assert_eq!(
            at_4.state.objects["obj_1"].versions,
            vec!["a_obj", "a_super"]
        );
        assert_eq!(at_4.state.head_seq, 4);
    }

    #[test]
    fn declare_head_jumps_the_evaluation_origin() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let head_atom = Atom::new(
            AtomKind::DeclareHead,
            "human:1",
            "session:a",
            json!({"base": {"type": "atom", "id": "a_layer"}, "reason": "revert_to"}),
        )
        .with_id("a_head");
        push(&mut log, head_atom);
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "shape"}),
            ),
        );

        let mut cache = StateAtCache::new();
        let head = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(head.origin_seq, 5, "declare_head 原子自身位于 seq 5");
        assert_eq!(
            head.state.declare_head.as_ref().map(|h| h.seq),
            Some(5),
            "求值起点跳到 declare_head"
        );
        assert!(head.state.objects.contains_key("obj_2"));
        assert!(
            !head.state.objects.contains_key("obj_1"),
            "declare_head 之前的对象不在跳变后的状态里"
        );
        assert!(head.state.is_consistent());

        let before = state_at(&log, 3, &mut cache).unwrap();
        assert!(before.state.objects.contains_key("obj_1"));
        assert_eq!(before.origin_seq, 0);
    }

    #[test]
    fn checkpoint_restore_jumps_to_anchor_seq() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::CreateCheckpoint,
                "a_ckpt",
                json!({"checkpoint_id": "ckpt_1", "name": "v1", "anchor_seq": 3}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Tombstone, "a_del", json!({"object_id": "obj_1"})),
        );
        assert_eq!(checkpoint_anchor_seq(&log, "ckpt_1", 5), Some(3));

        let engine = FoldEngine::new();
        let restore = engine
            .restore_checkpoint_atom("human:1", "session:a", "ckpt_1")
            .with_id("a_restore");
        push(&mut log, restore);

        let mut cache = StateAtCache::new();
        let head = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(head.origin_seq, 6);
        assert!(
            head.state.objects["obj_1"].is_alive(),
            "恢复到检查点锚定时刻，删除不再生效"
        );
        assert!(head.state.checkpoints.is_empty());
        assert_eq!(checkpoint_anchor_seq(&log, "ckpt_1", head.seq), Some(3));
    }

    #[test]
    fn incremental_fold_converges_with_full_fold() {
        let mut log = chain();
        let mut folder = IncrementalFolder::new();
        let step1 = folder.fold_head(&log).unwrap();
        assert_eq!(folder.incremental_steps(), 0);
        assert_eq!(folder.full_steps(), 1);

        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let step2 = folder.fold_head(&log).unwrap();
        push(
            &mut log,
            atom(AtomKind::Tombstone, "a_del", json!({"object_id": "obj_1"})),
        );
        let step3 = folder.fold_head(&log).unwrap();
        assert!(folder.incremental_steps() >= 2, "新增原子走增量前推");

        let mut cache = StateAtCache::new();
        let full = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(step1.state.head_seq, 3);
        assert_eq!(step2.state.head_seq, 4);
        assert_eq!(step3.state, full.state, "增量折叠必须与完整折叠收敛");
        assert!(full.state.is_consistent());
    }

    #[test]
    fn incremental_fold_falls_back_on_declare_head() {
        let mut log = chain();
        let mut folder = IncrementalFolder::new();
        folder.fold_head(&log).unwrap();
        let engine = FoldEngine::new();
        let head = engine
            .revert_to_atom("human:1", "session:a", "a_layer")
            .with_id("a_head");
        push(&mut log, head);
        let after = folder.fold_head(&log).unwrap();
        let mut cache = StateAtCache::new();
        let full = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(after.state, full.state);
        assert_eq!(after.origin_seq, 4);
        assert!(folder.full_steps() >= 2, "declare_head 触发完整求值");
    }

    #[test]
    fn cross_origin_revert_is_rejected_at_commit() {
        let mut log = chain();
        let engine = FoldEngine::new();
        let head = engine
            .revert_to_atom("human:1", "session:a", "a_layer")
            .with_id("a_head");
        push(&mut log, head);
        let mut cache = StateAtCache::new();
        let state = state_at(&log, log.head_seq(), &mut cache).unwrap().state;
        assert_eq!(state.eval_origin_seq(), 4);

        let none = |_: &crate::atom::BlobHash| false;
        let ctx = crate::log::CommitContext::new(&state, &none, "human:1", "session:a");
        let revert_old = atom(AtomKind::Revert, "a_rev_old", json!({"target": "a_obj"}));
        let error = log.append_validated(revert_old, &ctx).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);

        let revert_new = atom(AtomKind::Revert, "a_rev_new", json!({"target": "a_head"}));
        assert_eq!(
            log.append_validated(revert_new, &ctx).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    /// 一段"真实形状"的历史：`objects` 个对象，外加若干指向旧原子的撤销。
    fn history_with_reverts(objects: usize) -> AtomLog {
        let mut log = chain();
        let mut created: Vec<String> = Vec::new();
        for i in 0..objects {
            let id = format!("a_obj_{i}");
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &id,
                    json!({"object_id": format!("obj_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
            created.push(id);
            if i >= 8 && i % 8 == 0 {
                let target = created[created.len() - 3].clone();
                push(
                    &mut log,
                    atom(
                        AtomKind::Revert,
                        &format!("a_rev_{i}"),
                        json!({ "target": target }),
                    ),
                );
            }
        }
        log
    }

    /// **折叠警告滚动上限**（P-8）：警告向量只保留最近 [`MAX_FOLD_WARNINGS`] 条。
    #[test]
    fn fold_warnings_are_capped_to_the_most_recent() {
        let mut log = chain();
        let mut dup_seqs = Vec::new();
        for i in 0..200 {
            let seq = push(
                &mut log,
                atom(
                    AtomKind::CreateLayer,
                    &format!("a_dup_layer_{i}"),
                    json!({"layer_id": "layer_1"}),
                ),
            );
            dup_seqs.push(seq);
        }
        let engine = FoldEngine::new();
        let cold = engine.fold(&log).unwrap();
        assert_eq!(
            cold.warnings.len(),
            MAX_FOLD_WARNINGS,
            "200 条警告应截到上限 {} 条，实际 {} 条",
            MAX_FOLD_WARNINGS,
            cold.warnings.len()
        );
        assert_eq!(
            cold.warnings.first().map(|w| w.seq),
            Some(dup_seqs[72]),
            "上限应丢最旧的警告、留最近的"
        );
        assert_eq!(
            cold.warnings.last().map(|w| w.seq),
            Some(dup_seqs[199]),
            "上限应留住最新一条警告"
        );
        let mut folder = IncrementalFolder::new();
        let incremental = folder.fold_head(&log).unwrap();
        assert_eq!(
            incremental, cold,
            "增量折叠与完整求值在截断后仍须逐字段一致（state/suppressed/warnings）"
        );
        let seq201 = push(
            &mut log,
            atom(
                AtomKind::CreateLayer,
                "a_dup_layer_200",
                json!({"layer_id": "layer_1"}),
            ),
        );
        let cold2 = engine.fold(&log).unwrap();
        assert_eq!(cold2.warnings.len(), MAX_FOLD_WARNINGS);
        assert_eq!(
            cold2.warnings.first().map(|w| w.seq),
            Some(dup_seqs[73]),
            "追加一笔后窗口应向前滚一格"
        );
        assert_eq!(
            cold2.warnings.last().map(|w| w.seq),
            Some(seq201),
            "追加一笔后最新警告应是新原子那条"
        );
        let incremental2 = folder.fold_head(&log).unwrap();
        assert_eq!(incremental2, cold2, "滚动后两边仍须逐字段一致");
    }

    /// **判据（可红 ✓）**：日志里含 `revert`，在它上面继续追加提交（尤其是继续撤销旧原子）
    #[test]
    fn appending_reverts_never_falls_back_to_a_full_replay() {
        let mut log = history_with_reverts(120);
        let mut folder = IncrementalFolder::new();
        folder.fold_head(&log).unwrap();
        assert_eq!(folder.full_steps(), 1, "打开只应完整求值一次");
        let base_incremental = folder.incremental_steps();
        let suppressed = EffectiveActions::from_atoms(log.atoms())
            .suppressed()
            .clone();
        let targets: Vec<String> = log
            .iter()
            .rev()
            .filter(|a| a.kind == AtomKind::CreateObject && !suppressed.contains(&a.id))
            .take(9)
            .map(|a| a.id.clone())
            .collect();
        assert_eq!(targets.len(), 9);

        let mut reverts = 0usize;
        for (i, target) in targets.iter().enumerate() {
            push(
                &mut log,
                atom(
                    AtomKind::Revert,
                    &format!("a_late_revert_{i}"),
                    json!({ "target": target }),
                ),
            );
            reverts += 1;
            let incremental = folder.fold_head(&log).unwrap();
            let full = state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == full,
                "第 {i} 次撤销后必须与完整求值逐字段一致（state/suppressed/warnings）"
            );
        }

        assert_eq!(
            folder.full_steps(),
            1,
            "撤销旧原子不得退回完整求值（判定条件被改回去这里就会变红）"
        );
        assert_eq!(folder.incremental_steps(), base_incremental + reverts);
        assert_eq!(
            folder.rebase_steps(),
            reverts,
            "撤销旧原子走的是『从还原点续折』这一支"
        );
    }

    /// 等效性：交错的 `revert` / `reapply` / 撤销-撤销 下，**每一个前缀**的增量结果都必须
    #[test]
    fn incremental_fold_equals_full_replay_across_reverts() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_a",
                json!({"object_id": "obj_a", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_a1", json!({"target": "a_obj_a"})),
        );
        push(
            &mut log,
            atom(AtomKind::Reapply, "a_re_a1", json!({"target": "a_obj_a"})),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_a2", json!({"target": "a_obj_a"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_b",
                json!({"object_id": "obj_b", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super_b",
                json!({"object_id": "obj_b", "data": {"v": 2}}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_b", json!({"target": "a_super_b"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::Revert,
                "a_rev_a1_again",
                json!({"target": "a_rev_a1"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_c",
                json!({"object_id": "obj_c", "layer_id": "layer_1", "type": "shape"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Reapply, "a_re_c", json!({"target": "a_obj_c"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super_a",
                json!({"object_id": "obj_a", "data": {"v": 3}}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::Revert,
                "a_rev_super_a",
                json!({"target": "a_super_a"}),
            ),
        );

        let mut folder = IncrementalFolder::new();
        let mut chunks = 0usize;
        for upto in 1..=log.head_seq() {
            let incremental = folder.fold(&log, upto).unwrap();
            let full = state_at(&log, upto, &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == full,
                "seq {upto} 处增量折叠与完整求值分歧（state/suppressed/warnings）"
            );
            chunks += 1;
        }
        assert_eq!(chunks as u64, log.head_seq());
        let head = folder.fold_head(&log).unwrap();
        assert_eq!(
            head,
            state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap()
        );
    }

    /// 还原点在"撤销状态变化"之后必须作废：否则会拿一份**陈旧**的完整状态当续折起点。
    #[test]
    fn stale_resume_points_are_dropped_when_a_revert_lands() {
        let mut log = chain();
        let mut folder = IncrementalFolder::new();
        folder.fold_head(&log).unwrap();
        for i in 0..80 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_fill_{i}"),
                    json!({"object_id": format!("obj_fill_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
            folder.fold_head(&log).unwrap();
        }
        let doc_id = log.by_seq(1).unwrap().id.clone();
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_doc", json!({ "target": doc_id })),
        );
        let after_first = folder.fold_head(&log).unwrap();
        assert!(
            after_first == state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap(),
            "① 之后就必须与完整求值一致"
        );

        let middle = log
            .iter()
            .find(|a| a.kind == AtomKind::CreateObject && a.seq > 40)
            .expect("中间应有一个建对象原子")
            .id
            .clone();
        push(
            &mut log,
            atom(
                AtomKind::Revert,
                "a_rev_middle",
                json!({ "target": middle }),
            ),
        );
        let incremental = folder.fold_head(&log).unwrap();
        let full = state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap();
        assert!(
            incremental == full,
            "陈旧还原点会让状态悄悄偏离完整求值：doc_id={:?}（应已被撤销）",
            incremental.state.doc_id
        );
        assert_eq!(
            incremental.state.doc_id, None,
            "① 撤销的 create_document 不能复活"
        );
    }

    /// **P0「状态丢失」判据**：在"检查点与撤销高度交错"的长日志上，**每一个前缀**的
    #[test]
    fn incremental_and_cold_replay_agree_at_every_seq_on_a_checkpoint_heavy_log() {
        let scenario = generate(&ScenarioConfig {
            seed: 0x9E37_79B9_7F4A_7C15,
            steps: 1200,
            blob_bytes: 0,
            snapshot_window: 0,
            revert_permille: 300,
            sampling_permille: 20,
            max_entities: 8,
        });
        let log = &scenario.log;
        let head = log.head_seq();

        let checkpoint_seqs: Vec<Seq> = log
            .iter()
            .filter(|a| a.kind == AtomKind::CreateCheckpoint)
            .map(|a| a.seq)
            .collect();
        let reverts: Vec<&Atom> = log.iter().filter(|a| a.kind == AtomKind::Revert).collect();
        let crossing = reverts
            .iter()
            .filter(|revert| {
                let Some(target_seq) = revert
                    .payload
                    .get("target")
                    .and_then(Value::as_str)
                    .and_then(|target| log.get(target))
                    .map(|target| target.seq)
                else {
                    return false;
                };
                checkpoint_seqs
                    .iter()
                    .any(|ckpt| *ckpt > target_seq && *ckpt < revert.seq)
            })
            .count();
        assert!(
            checkpoint_seqs.len() >= 5,
            "样例日志的检查点太少（{}）⇒ 覆盖不到交错",
            checkpoint_seqs.len()
        );
        assert!(
            reverts.len() >= 40,
            "样例日志的撤销太少（{}）⇒ 覆盖不到交错",
            reverts.len()
        );
        assert!(
            crossing >= 10,
            "跨检查点的撤销太少（{crossing}）⇒ 覆盖不到事故日志的结构"
        );
        eprintln!(
            "结构：atoms={head} checkpoints={} reverts={} crossing={}",
            checkpoint_seqs.len(),
            reverts.len(),
            crossing
        );

        let mut folder = IncrementalFolder::new();
        for n in 1..=head {
            let incremental = folder.fold(log, n).unwrap();
            let cold = state_at(log, n, &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == cold,
                "seq {n} 处增量折叠与冷重放分歧：state={} suppressed={} warnings={}",
                incremental.state == cold.state,
                incremental.suppressed == cold.suppressed,
                incremental.warnings == cold.warnings
            );
        }

        let cold_head = state_at(log, head, &mut StateAtCache::new()).unwrap();
        assert_eq!(
            cold_head.state, scenario.final_state,
            "日志冷重放与提交路径的状态不一致 ⇒ 写下的东西重放不出来"
        );
        assert_eq!(
            folder.fold_head(log).unwrap(),
            cold_head,
            "head 处增量结果必须与冷重放逐字段一致"
        );
    }

    /// **期 B 判据 1**：`fold_from()`（调用方持有状态本体）逐条前推，
    #[test]
    fn fold_from_matches_full_replay_stepwise_with_reverts() {
        let log = history_with_reverts(120);
        let head = log.head_seq();
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        let mut rebased = false;
        for n in 1..=head {
            let incremental = folder.fold_from(&log, &mut doc_state, n).unwrap();
            let cold = state_at(&log, n, &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == cold,
                "seq {n} 处 fold_from 与冷重放分歧（state/suppressed/warnings）"
            );
            if folder.rebase_steps() > 0 {
                rebased = true;
            }
            doc_state = incremental.state;
        }
        assert!(
            rebased,
            "撤销旧原子应至少走一次续折，否则没测到 stride 还原点"
        );
        let cold_head = state_at(&log, head, &mut StateAtCache::new()).unwrap();
        assert_eq!(
            serde_json::to_vec(&doc_state).unwrap(),
            serde_json::to_vec(&cold_head.state).unwrap(),
            "终态序列化必须逐字节相同"
        );
    }

    /// **期 B 判据 2**：`fold_from()` 步只在步长点留状态本体。
    #[test]
    fn fold_from_retains_state_only_at_stride_points() {
        let mut log = chain();
        for i in 0..80 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_s_{i}"),
                    json!({"object_id": format!("obj_s_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
        }
        let head = log.head_seq();
        assert!(head >= 64, "日志要盖过两个步长点");
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        for n in 1..=head {
            let incremental = folder.fold_from(&log, &mut doc_state, n).unwrap();
            let cold = state_at(&log, n, &mut StateAtCache::new()).unwrap();
            assert_eq!(incremental, cold, "seq {n} 处 fold_from 必须与冷重放一致");
            let tracked = folder.last.as_ref().expect("每步后跟踪头必须存在");
            assert!(
                tracked.state.is_none(),
                "seq {n} 处跟踪头不得保留状态本体（应由调用方持有）"
            );
            doc_state = incremental.state;
        }
        let stride_seqs: Vec<Seq> = folder.stride.iter().map(|(seq, _)| *seq).collect();
        assert!(
            stride_seqs.contains(&32),
            "步长点 32 必须有还原点，实际 stride={stride_seqs:?}"
        );
        assert!(
            stride_seqs.contains(&64),
            "步长点 64 必须有还原点，实际 stride={stride_seqs:?}"
        );
        assert!(
            !stride_seqs.contains(&33),
            "非步长点 33 不得有还原点，实际 stride={stride_seqs:?}"
        );
    }

    /// **期 B 判据 3**：交回的状态与跟踪头对不上时必须回完整求值、结果仍正确。
    #[test]
    fn fold_from_falls_back_when_base_seq_mismatches() {
        let mut log = chain();
        for i in 0..10 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_m_{i}"),
                    json!({"object_id": format!("obj_m_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
        }
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        for n in 1..=log.head_seq() {
            let step = folder.fold_from(&log, &mut doc_state, n).unwrap();
            doc_state = step.state;
        }
        assert_eq!(folder.last.as_ref().unwrap().seq, 13);
        let mut early = IncrementalFolder::new();
        let mut early_state = DocumentState::empty();
        for n in 1..=5 {
            let step = early.fold_from(&log, &mut early_state, n).unwrap();
            early_state = step.state;
        }
        assert_eq!(early_state.head_seq, 5);
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_m_new",
                json!({"object_id": "obj_m_new", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let head = log.head_seq();
        assert_eq!(head, 14);
        let mut wrong_base = early_state;
        let recovered = folder.fold_from(&log, &mut wrong_base, head).unwrap();
        let cold = state_at(&log, head, &mut StateAtCache::new()).unwrap();
        assert_eq!(
            recovered, cold,
            "守卫回退后的结果必须与冷重放一致（旧状态不得被当成 current）"
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_m_new2",
                json!({"object_id": "obj_m_new2", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let head2 = log.head_seq();
        let mut doc_state2 = recovered.state;
        let next = folder.fold_from(&log, &mut doc_state2, head2).unwrap();
        assert_eq!(
            next,
            state_at(&log, head2, &mut StateAtCache::new()).unwrap(),
            "回退后下一笔必须能正常前推"
        );
    }

    /// **期 B 判据 4**：`fold_from()` 跨 `declare_head` 跳变仍与冷重放一致。
    #[test]
    fn fold_from_survives_declare_head_jump() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let engine = FoldEngine::new();
        let head_atom = engine
            .revert_to_atom("human:1", "session:a", "a_layer")
            .with_id("a_head");
        push(&mut log, head_atom);
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "shape"}),
            ),
        );
        let head = log.head_seq();
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        for n in 1..=head {
            let step = folder.fold_from(&log, &mut doc_state, n).unwrap();
            assert_eq!(
                step,
                state_at(&log, n, &mut StateAtCache::new()).unwrap(),
                "seq {n} 处 fold_from（含跳变）必须与冷重放一致"
            );
            doc_state = step.state;
        }
        let full_after_jump = folder.full_steps();
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj3",
                json!({"object_id": "obj_3", "layer_id": "layer_1", "type": "shape"}),
            ),
        );
        let head2 = log.head_seq();
        let step = folder.fold_from(&log, &mut doc_state, head2).unwrap();
        assert_eq!(
            step,
            state_at(&log, head2, &mut StateAtCache::new()).unwrap(),
            "跳变后一笔必须与冷重放一致"
        );
        assert_eq!(
            folder.full_steps(),
            full_after_jump,
            "跳变后一笔应当前推，不应再完整求值"
        );
    }

    #[test]
    fn fold_append_with_log_revert_reapply_matches_full_fold() {
        let mut log = AtomLog::new();
        let mut folder = IncrementalFolder::new();
        let mut state = DocumentState::empty();

        let doc = Atom::new(
            AtomKind::CreateDocument,
            "u",
            "s",
            json!({"doc_id": "d1", "width": 512, "height": 512}),
        );
        let s1 = Atom::new(
            AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o1",
                "layer_id": "layer_default",
                "points": [{"x": 10.0, "y": 10.0}, {"x": 20.0, "y": 20.0}]
            }),
        );
        let s1_id = s1.id.clone();
        let s2 = Atom::new(
            AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o2",
                "layer_id": "layer_default",
                "points": [{"x": 30.0, "y": 30.0}, {"x": 40.0, "y": 40.0}]
            }),
        );
        let s2_id = s2.id.clone();

        for atom in [doc, s1, s2] {
            let seq = log.append(atom).unwrap().seq();
            let stored = log.by_seq(seq).unwrap().clone();
            let base = std::mem::take(&mut state);
            match folder.fold_append_with_log(&log, base, &stored) {
                FoldAppend::Applied(at) => state = at.state,
                FoldAppend::NotApplicable(_) => panic!("expected fast append"),
            }
        }

        // Revert s2 (fast O(1) inverse-fold)
        let rev = Atom::new(AtomKind::Revert, "u", "s", json!({"target": s2_id}));
        let seq = log.append(rev).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::Applied(at) => state = at.state,
            FoldAppend::NotApplicable(_) => panic!("expected O(1) revert"),
        }
        assert!(!state.objects.contains_key("o2"));
        assert_eq!(
            state,
            state_at(&log, log.head_seq(), &mut StateAtCache::with_capacity(4))
                .unwrap()
                .state
        );

        // Reapply s2 (fast O(1) reapply)
        let reapp = Atom::new(AtomKind::Reapply, "u", "s", json!({"target": s2_id}));
        let seq = log.append(reapp).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::Applied(at) => state = at.state,
            FoldAppend::NotApplicable(_) => panic!("expected O(1) reapply"),
        }
        assert!(state.objects.contains_key("o2"));
        assert_eq!(
            state,
            state_at(&log, log.head_seq(), &mut StateAtCache::with_capacity(4))
                .unwrap()
                .state
        );

        // Move o1 then revert s1: must fall back cleanly (NotApplicable) because Move depends on o1
        let mv = Atom::new(
            AtomKind::Move,
            "u",
            "s",
            json!({"object_id": "o1", "dx": 5.0, "dy": 5.0}),
        );
        let seq = log.append(mv).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::Applied(at) => state = at.state,
            FoldAppend::NotApplicable(_) => panic!("expected fast append for Move"),
        }
        let rev_s1 = Atom::new(AtomKind::Revert, "u", "s", json!({"target": s1_id}));
        let seq = log.append(rev_s1).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::NotApplicable(mut base) => {
                state = folder
                    .fold_from(&log, &mut base, log.head_seq())
                    .unwrap()
                    .state;
            }
            FoldAppend::Applied(_) => panic!("must not O(1) revert when later Move touched o1"),
        }
        assert_eq!(
            state,
            state_at(&log, log.head_seq(), &mut StateAtCache::with_capacity(4))
                .unwrap()
                .state
        );
    }
}
