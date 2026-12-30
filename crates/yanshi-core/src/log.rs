//! Append-Only 原子日志（设计文档 5.1 / 12.1 / 12.2）。

use crate::atom::{Atom, AtomId, AtomKind, BlobHash};
use crate::conflict::{find_conflict, is_sampling_replace};
use crate::error::{ErrorCode, ErrorContext, Result, YanshiError};
use crate::ids::Seq;
use crate::state::{DocumentState, HeadBase};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

/// 追加结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AppendOutcome {
    /// 首次写入，获得新 seq。
    Appended {
        /// 权威序号。
        seq: Seq,
    },
    /// id 已存在：幂等命中，返回既有 seq。
    Duplicate {
        /// 既有权威序号。
        seq: Seq,
    },
}

impl AppendOutcome {
    /// 权威序号。
    pub fn seq(self) -> Seq {
        match self {
            Self::Appended { seq } | Self::Duplicate { seq } => seq,
        }
    }

    /// 是否首次写入。
    pub fn is_appended(self) -> bool {
        matches!(self, Self::Appended { .. })
    }
}

/// 提交时校验所需的上下文（设计文档 12.2）。
pub struct CommitContext<'a> {
    /// 当前状态（当前 HEAD 的折叠结果）。
    pub state: &'a DocumentState,
    /// blob 是否存在（提交顺序协议：blob 先行，原子后行）。
    pub blob_exists: &'a dyn Fn(&BlobHash) -> bool,
    /// 提交者。
    pub actor: &'a str,
    /// 提交会话。
    pub session: &'a str,
    /// 是否允许跨 actor revert（默认 false，需 owner 权限，设计文档 12.5）。
    pub allow_cross_actor_revert: bool,
}

impl<'a> CommitContext<'a> {
    /// 构造。测试或不涉及 blob 的场景可传入恒返回 `false` 的闭包。
    pub fn new(
        state: &'a DocumentState,
        blob_exists: &'a dyn Fn(&BlobHash) -> bool,
        actor: &'a str,
        session: &'a str,
    ) -> Self {
        Self {
            state,
            blob_exists,
            actor,
            session,
            allow_cross_actor_revert: false,
        }
    }

    /// 允许跨 actor revert。
    pub fn allow_cross_actor_revert(mut self, allow: bool) -> Self {
        self.allow_cross_actor_revert = allow;
        self
    }
}

/// 冲突检测的并发窗口上限，与设计文档 6.2 的重放上限一致。
pub const CONFLICT_WINDOW_ATOMS: Seq = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefMode {
    /// 必须存在且未删除。
    MustExist,
    /// 必须不存在（创建类原子）。
    MustNotExist,
    /// 不检查。
    Ignore,
}

fn object_ref_mode(kind: AtomKind) -> RefMode {
    match kind {
        AtomKind::CreateObject | AtomKind::ImportImage => RefMode::MustNotExist,
        AtomKind::Supersede
        | AtomKind::Move
        | AtomKind::Transform
        | AtomKind::SetProperty
        | AtomKind::Tombstone => RefMode::MustExist,
        AtomKind::DrawStroke
        | AtomKind::DrawShape
        | AtomKind::DrawText
        | AtomKind::Fill
        | AtomKind::Erase
        | AtomKind::Retouch
        | AtomKind::Liquify => RefMode::Ignore,
        _ => RefMode::Ignore,
    }
}

fn layer_ref_mode(kind: AtomKind) -> RefMode {
    match kind {
        AtomKind::CreateLayer => RefMode::MustNotExist,
        AtomKind::CreateDocument => RefMode::Ignore,
        _ => RefMode::MustExist,
    }
}

fn aux_ref_mode(kind: AtomKind) -> RefMode {
    match kind {
        AtomKind::CreateMask | AtomKind::CreateSelection | AtomKind::CreateStyle => {
            RefMode::MustNotExist
        }
        AtomKind::CreateDocument => RefMode::Ignore,
        _ => RefMode::MustExist,
    }
}

/// Append-Only 原子日志。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AtomLog {
    atoms: Vec<Atom>,
    #[serde(skip)]
    by_id: HashMap<AtomId, usize>,
    next_seq: Seq,
}

impl AtomLog {
    /// 空日志。服务端分配的 seq 从 1 开始，0 表示未提交。
    pub fn new() -> Self {
        Self {
            atoms: Vec::new(),
            by_id: HashMap::new(),
            next_seq: 1,
        }
    }

    /// 由已带 seq 的原子恢复日志（服务端重启恢复、测试构造）。
    pub fn with_base_seq(base_seq: Seq, atoms: Vec<Atom>) -> Result<Self> {
        let mut log = Self::with_atoms(atoms)?;
        log.next_seq = log.next_seq.max(base_seq + 1);
        Ok(log)
    }

    /// **从一批原子建日志** ✓（会按 `(seq, id)` 排序 ✓、查重复 ✓、并把 `next_seq` 推到"末个 + 1" ✓）。
    pub fn with_atoms(mut atoms: Vec<Atom>) -> Result<Self> {
        atoms.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.id.cmp(&b.id)));
        let mut log = Self::new();
        for atom in atoms {
            if !atom.is_submitted() {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("原子 {} 缺少权威 seq", atom.id)),
                )
                .with_atom(atom.id.clone()));
            }
            if log.by_id.contains_key(&atom.id) {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("原子 id 重复: {}", atom.id)),
                )
                .with_atom(atom.id.clone()));
            }
            if log
                .atoms
                .last()
                .is_some_and(|existing| existing.seq == atom.seq)
            {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!("seq {} 重复", atom.seq)),
                )
                .with_atom(atom.id.clone()));
            }
            log.next_seq = log.next_seq.max(atom.seq + 1);
            log.by_id.insert(atom.id.clone(), log.atoms.len());
            log.atoms.push(atom);
        }
        Ok(log)
    }

    /// 无条件追加（服务端内部、测试与重放路径）。按 id 幂等去重。
    pub fn append(&mut self, mut atom: Atom) -> Result<AppendOutcome> {
        if let Some(index) = self.by_id.get(&atom.id) {
            return Ok(AppendOutcome::Duplicate {
                seq: self.atoms[*index].seq,
            });
        }
        atom.seq = self.next_seq;
        self.next_seq += 1;
        self.by_id.insert(atom.id.clone(), self.atoms.len());
        self.atoms.push(atom);
        Ok(AppendOutcome::Appended {
            seq: self.next_seq - 1,
        })
    }

    /// **并入"别的写者"已经落盘的原子**（第 754 轮；台账三百三十的下一步）
    pub fn adopt(&mut self, extra: Vec<Atom>) {
        let mut need_reorder = false;
        for atom in extra {
            if self.by_id.contains_key(&atom.id) {
                continue;
            }
            self.next_seq = self.next_seq.max(atom.seq + 1);
            let is_tail = self.atoms.last().is_none_or(|last| last.seq <= atom.seq);
            let idx = self.atoms.len();
            self.by_id.insert(atom.id.clone(), idx);
            self.atoms.push(atom);
            if !is_tail {
                need_reorder = true;
            }
        }
        if need_reorder {
            self.atoms.sort_by_key(|a| a.seq);
            self.by_id.clear();
            self.by_id.reserve(self.atoms.len());
            for (idx, atom) in self.atoms.iter().enumerate() {
                self.by_id.insert(atom.id.clone(), idx);
            }
        }
    }

    /// 提交时校验（设计文档 12.2）+ 追加。
    pub fn append_validated(
        &mut self,
        atom: Atom,
        commit: &CommitContext<'_>,
    ) -> Result<AppendOutcome> {
        if let Some(index) = self.by_id.get(&atom.id) {
            return Ok(AppendOutcome::Duplicate {
                seq: self.atoms[*index].seq,
            });
        }
        self.validate_commit(&atom, commit)?;
        self.append(atom)
    }

    /// 仅做提交时校验，不写入。
    pub fn validate_commit(&self, atom: &Atom, commit: &CommitContext<'_>) -> Result<()> {
        self.validate_blobs(atom, commit)?;
        self.validate_primary_refs(atom, commit.state)?;
        self.validate_secondary_refs(atom, commit.state)?;
        self.validate_instance_cycles(atom, commit.state)?;
        self.validate_layer_parent_cycles(atom, commit.state)?;
        self.validate_object_type(atom)?;
        self.validate_property_values(atom)?;
        self.validate_document_size(atom)?;
        self.validate_lock(atom, commit.state)?;
        self.validate_history_refs(atom, commit)?;
        self.validate_conflict(atom)?;
        Ok(())
    }

    fn validate_blobs(&self, atom: &Atom, commit: &CommitContext<'_>) -> Result<()> {
        for hash in atom.all_blob_refs() {
            if !(commit.blob_exists)(&hash) {
                return Err(YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!(
                        "原子 {} 引用的 blob 尚未上传（违反提交顺序协议）",
                        atom.id
                    )),
                )
                .with_atom(atom.id.clone())
                .with_blob(hash.to_string()));
            }
        }
        Ok(())
    }

    fn validate_primary_refs(&self, atom: &Atom, state: &DocumentState) -> Result<()> {
        let primary_object = atom.object_id().map(str::to_owned);
        let primary_layer = atom.layer_id().map(str::to_owned);

        if let Some(object_id) = &primary_object {
            match object_ref_mode(atom.kind) {
                RefMode::MustExist => {
                    check_object_exists(state, &atom.id, object_id, atom.kind)?;
                }
                RefMode::MustNotExist => {
                    if state.objects.contains_key(object_id) {
                        return Err(YanshiError::new(
                            ErrorCode::PreconditionFailed,
                            ErrorContext::detail(format!("对象 {object_id} 已存在")),
                        )
                        .with_atom(atom.id.clone())
                        .with_object(object_id.clone()));
                    }
                }
                RefMode::Ignore => {}
            }
        }
        if atom.kind == AtomKind::SetProperty {
            if let (Some(key), Some(value)) = (
                crate::atom::payload_str(&atom.payload, "key"),
                atom.payload
                    .get("value")
                    .and_then(serde_json::Value::as_str),
            ) {
                let alive = match key {
                    "mask_id" => state.masks.get(value).is_some_and(|m| !m.is_deleted()),
                    "style_id" => state.styles.get(value).is_some_and(|s| !s.is_deleted()),
                    "parent_id" | "layer_id" => state.layer_alive(value),
                    _ => true,
                };
                if !alive {
                    return Err(YanshiError::new(
                        ErrorCode::ReferenceNotFound,
                        ErrorContext::detail(format!(
                            "set_property {key} 引用的实体 {value} 不存在或已删除"
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
        }
        if aux_ref_mode(atom.kind) == RefMode::MustNotExist {
            if let Some(mask_id) = crate::atom::payload_str(&atom.payload, "mask_id") {
                let mode = crate::atom::payload_str(&atom.payload, "mode").unwrap_or("new");
                if mode == "new" && state.mask_alive(mask_id) {
                    return Err(YanshiError::new(
                        ErrorCode::PreconditionFailed,
                        ErrorContext::detail(format!("蒙版 {mask_id} 已存在")),
                    )
                    .with_atom(atom.id.clone()));
                }
                if mode != "new" && !state.mask_alive(mask_id) {
                    return Err(YanshiError::new(
                        ErrorCode::ReferenceNotFound,
                        ErrorContext::detail(format!(
                            "蒙版 {mask_id} 不存在，mode={mode} 只能修改现有蒙版"
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
            if let Some(selection_id) = crate::atom::payload_str(&atom.payload, "selection_id") {
                let mode = crate::atom::payload_str(&atom.payload, "mode").unwrap_or("new");
                if mode == "new" && state.selection_alive(selection_id) {
                    return Err(YanshiError::new(
                        ErrorCode::PreconditionFailed,
                        ErrorContext::detail(format!(
                            "选区 {selection_id} 已存在（要改它请传 mode=add/subtract/intersect）"
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
            if let Some(style_id) = crate::atom::payload_str(&atom.payload, "style_id") {
                if state.style_alive(style_id) {
                    return Err(YanshiError::new(
                        ErrorCode::PreconditionFailed,
                        ErrorContext::detail(format!("风格 {style_id} 已存在")),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
        }
        if let Some(layer_id) = &primary_layer {
            match layer_ref_mode(atom.kind) {
                RefMode::MustExist => {
                    check_layer_exists(state, &atom.id, layer_id, atom.kind)?;
                }
                RefMode::MustNotExist => {
                    if state.layer_alive(layer_id) {
                        return Err(YanshiError::new(
                            ErrorCode::PreconditionFailed,
                            ErrorContext::detail(format!("图层 {layer_id} 已存在")),
                        )
                        .with_atom(atom.id.clone())
                        .with_layer(layer_id.clone()));
                    }
                }
                RefMode::Ignore => {}
            }
        }
        Ok(())
    }

    /// 实例成环（设计 9.3 ✓）：创建实例 ✓ 与改写 `master_ref` ✓ 两条入口都查 ✓。
    fn validate_instance_cycles(&self, atom: &Atom, state: &DocumentState) -> Result<()> {
        let master = if atom.kind == AtomKind::CreateObject
            && atom.payload.get("type").and_then(serde_json::Value::as_str) == Some("instance")
        {
            atom.payload
                .get("data")
                .and_then(|data| data.get("master_ref"))
                .and_then(|master_ref| master_ref.get("object_id"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        } else if atom.kind == AtomKind::SetProperty
            && atom.payload.get("key").and_then(serde_json::Value::as_str) == Some("master_ref")
        {
            atom.payload
                .get("value")
                .and_then(|value| value.get("object_id"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        } else {
            None
        };
        let (Some(master), Some(object_id)) = (
            master,
            atom.payload
                .get("object_id")
                .and_then(serde_json::Value::as_str),
        ) else {
            return Ok(());
        };
        crate::fold::check_instance_cycle(state, object_id, &master)
    }

    /// 图层父链成环（2026-10-28，审计 Batch 2）：`CreateLayer.parent_id` ✓ 与
    fn validate_layer_parent_cycles(&self, atom: &Atom, state: &DocumentState) -> Result<()> {
        let parent = match atom.kind {
            AtomKind::CreateLayer => atom.payload.get("parent_id"),
            AtomKind::SetProperty
                if atom.payload.get("key").and_then(serde_json::Value::as_str)
                    == Some("parent_id") =>
            {
                atom.payload.get("value")
            }
            _ => None,
        };
        let (Some(parent), Some(layer_id)) = (
            parent.and_then(serde_json::Value::as_str),
            atom.payload
                .get("layer_id")
                .and_then(serde_json::Value::as_str),
        ) else {
            return Ok(());
        };
        crate::fold::check_layer_parent_cycle(state, layer_id, parent)
    }

    fn validate_secondary_refs(&self, atom: &Atom, state: &DocumentState) -> Result<()> {
        if matches!(
            atom.kind,
            AtomKind::Comment
                | AtomKind::Suggest
                | AtomKind::AcceptSuggestion
                | AtomKind::RejectSuggestion
        ) {
            return Ok(());
        }
        let primary_object = atom.object_id();
        for object_id in &atom.refs.objects {
            if primary_object == Some(object_id.as_str()) {
                continue;
            }
            check_object_exists(state, &atom.id, object_id, atom.kind)?;
        }
        let primary_layer = atom.layer_id();
        for layer_id in &atom.refs.layers {
            if primary_layer == Some(layer_id.as_str()) {
                continue;
            }
            if !state.layer_alive(layer_id) {
                return Err(YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!("引用的图层 {layer_id} 不存在")),
                )
                .with_atom(atom.id.clone())
                .with_layer(layer_id.clone()));
            }
        }
        let primary_mask = if atom.kind == AtomKind::CreateMask {
            crate::atom::payload_str(&atom.payload, "mask_id")
        } else {
            None
        };
        let primary_selection = if atom.kind == AtomKind::CreateSelection {
            crate::atom::payload_str(&atom.payload, "selection_id")
        } else {
            None
        };
        let primary_style = if atom.kind == AtomKind::CreateStyle {
            crate::atom::payload_str(&atom.payload, "style_id")
        } else {
            None
        };
        for mask_id in &atom.refs.masks {
            if primary_mask == Some(mask_id.as_str()) {
                continue;
            }
            if state.masks.get(mask_id).is_none_or(|m| m.is_deleted()) {
                return Err(YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!("引用的蒙版 {mask_id} 不存在")),
                )
                .with_atom(atom.id.clone()));
            }
        }
        for selection_id in &atom.refs.selections {
            if primary_selection == Some(selection_id.as_str()) {
                continue;
            }
            if state
                .selections
                .get(selection_id)
                .is_none_or(|s| s.is_deleted())
            {
                return Err(YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!("引用的选区 {selection_id} 不存在")),
                )
                .with_atom(atom.id.clone()));
            }
        }
        for style_id in &atom.refs.styles {
            if primary_style == Some(style_id.as_str()) {
                continue;
            }
            if state.styles.get(style_id).is_none_or(|s| s.is_deleted()) {
                return Err(YanshiError::new(
                    ErrorCode::ReferenceNotFound,
                    ErrorContext::detail(format!("引用的风格 {style_id} 不存在")),
                )
                .with_atom(atom.id.clone()));
            }
        }
        Ok(())
    }

    /// **未知的对象类型必须被拒绝** ✓ —— 否则会被静默兜底成笔迹 ✗。
    fn validate_object_type(&self, atom: &Atom) -> Result<()> {
        if !matches!(atom.kind, AtomKind::CreateObject | AtomKind::ImportImage) {
            return Ok(());
        }
        let Some(declared) = atom.payload.get("type").and_then(serde_json::Value::as_str) else {
            return Ok(());
        };
        let known = [
            "stroke",
            "shape",
            "text",
            "adjustment",
            "filter",
            "raster_patch",
            "retouch",
            "liquify",
            "instance",
            "group",
            "path",
        ];
        if known.contains(&declared) {
            return Ok(());
        }
        Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!(
                "未知的对象类型 {declared}（已知：{}）—— 写错类型会被静默当成笔迹，所以这里直接拒绝",
                known.join(", ")
            )),
        )
        .with_atom(atom.id.clone()))
    }

    /// **`set_property` 的值类型校验** ✓（第 1440 轮审计）。
    fn validate_property_values(&self, atom: &Atom) -> Result<()> {
        if atom.kind != AtomKind::SetProperty {
            return Ok(());
        }
        let Some(key) = atom.payload.get("key").and_then(serde_json::Value::as_str) else {
            return Ok(());
        };
        let value = atom
            .payload
            .get("value")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let reject = |expect: &str| -> Result<()> {
            Err(YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!(
                    "set_property(key={key}) 的值不合法：需要{expect}，收到 {value} —— \
                     拒绝静默保持旧值或取默认（第 1440 轮）"
                )),
            )
            .with_atom(atom.id.clone()))
        };
        match key {
            "visible" | "locked" | "alpha_lock" | "clipping_mask" | "enabled" => {
                if !value.is_boolean() {
                    return reject("布尔");
                }
            }
            "z_index" => {
                if value.as_i64().is_none() {
                    return reject("整数");
                }
            }
            "opacity" => {
                if !value.is_number() {
                    return reject("数值");
                }
            }
            "type" => {
                let object_side = atom.payload.get("object_id").is_some();
                let known: &[&str] = if object_side {
                    &[
                        "stroke",
                        "shape",
                        "text",
                        "adjustment",
                        "filter",
                        "raster_patch",
                        "retouch",
                        "liquify",
                        "instance",
                        "group",
                        "path",
                    ]
                } else {
                    &["raster", "vector", "layer_group", "mask"]
                };
                let declared = value.as_str();
                if !declared.is_some_and(|d| known.contains(&d)) {
                    return reject(if object_side {
                        "已知对象类型字符串"
                    } else {
                        "已知图层类型字符串"
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// **`create_document` 的宽高必须是有界整数** ✓（第 1440 轮审计）。
    fn validate_document_size(&self, atom: &Atom) -> Result<()> {
        if atom.kind != AtomKind::CreateDocument {
            return Ok(());
        }
        for key in ["width", "height"] {
            let Some(value) = atom.payload.get(key) else {
                continue;
            };
            let whole = value
                .as_u64()
                .or_else(|| {
                    value.as_f64().and_then(|f| {
                        if f.fract() == 0.0 && f > 0.0 && f <= u64::from(u32::MAX) as f64 {
                            Some(f as u64)
                        } else {
                            None
                        }
                    })
                })
                .filter(|n| *n > 0 && *n <= 65535);
            if whole.is_none() {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!(
                        "create_document 的 {key} 必须是 1..=65535 的整数，收到 {value} —— \
                        非法值若被静默取 0 或按 u32 截断，会得到没有信号的空文档（第 1440 轮）"
                    )),
                )
                .with_atom(atom.id.clone()));
            }
        }
        Ok(())
    }

    /// **锁定必须被强制** ✓ —— 否则"锁定图层"只是个**点了没用的标签** ✗。
    fn validate_lock(&self, atom: &Atom, state: &DocumentState) -> Result<()> {
        if atom.kind == AtomKind::SetProperty {
            let key = atom.payload.get("key").and_then(serde_json::Value::as_str);
            if matches!(key, Some("locked") | Some("visible")) {
                return Ok(());
            }
        }
        let targets_object = atom
            .payload
            .get("object_id")
            .and_then(serde_json::Value::as_str);
        if let Some(object_id) = targets_object {
            if let Some(object) = state.objects.get(object_id) {
                let layer_locked = state
                    .layers
                    .get(object.layer_id.as_str())
                    .map(|layer| layer.locked)
                    .unwrap_or(false);
                let blocked_by = if object.locked {
                    "对象自身已锁定"
                } else if layer_locked {
                    "所在图层已锁定"
                } else {
                    return Ok(());
                };
                return Err(YanshiError::new(
                    ErrorCode::PermissionDenied,
                    ErrorContext::detail(format!(
                        "不能修改 {object_id}：{blocked_by}（先解锁再操作；改 locked/visible 不受限制）"
                    )),
                )
                .with_atom(atom.id.clone()));
            }
            if let Some(layer_id) = atom
                .payload
                .get("layer_id")
                .and_then(serde_json::Value::as_str)
            {
                let locked = state
                    .layers
                    .get(layer_id)
                    .map(|layer| layer.locked)
                    .unwrap_or(false);
                if locked {
                    return Err(YanshiError::new(
                        ErrorCode::PermissionDenied,
                        ErrorContext::detail(format!(
                            "不能在锁定的图层 {layer_id} 上新建对象（先解锁）"
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
        }
        Ok(())
    }

    fn validate_history_refs(&self, atom: &Atom, commit: &CommitContext<'_>) -> Result<()> {
        match atom.kind {
            AtomKind::Revert | AtomKind::Reapply => {
                let Some(target_id) = atom.target_atom() else {
                    return Err(YanshiError::new(
                        ErrorCode::InvalidArgument,
                        ErrorContext::detail(format!("{} 缺少 target", atom.kind)),
                    )
                    .with_atom(atom.id.clone()));
                };
                let Some(target) = self.get(target_id) else {
                    return Err(YanshiError::new(
                        ErrorCode::ReferenceNotFound,
                        ErrorContext::detail(format!("目标原子 {target_id} 不在日志中")),
                    )
                    .with_atom(atom.id.clone()));
                };
                let revertible = target.kind.is_state_effect()
                    || matches!(target.kind, AtomKind::Revert | AtomKind::Reapply);
                if !revertible {
                    return Err(YanshiError::new(
                        ErrorCode::InvalidArgument,
                        ErrorContext::detail(format!(
                            "不能 {} 协作原子 {}（{}）—— 只有产生状态效果的原子与 revert/reapply 本身可以撤销",
                            atom.kind, target.id, target.kind
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
                if target.seq <= commit.state.eval_origin_seq() {
                    return Err(YanshiError::new(
                        ErrorCode::InvalidArgument,
                        ErrorContext::detail(format!(
                            "目标原子 {} (seq {}) 位于当前求值起点 seq {} 之前，需先回到该起点或重新提交等价操作",
                            target.id,
                            target.seq,
                            commit.state.eval_origin_seq()
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
                if atom.kind == AtomKind::Revert
                    && target.actor != commit.actor
                    && !commit.allow_cross_actor_revert
                {
                    return Err(YanshiError::new(
                        ErrorCode::PermissionDenied,
                        ErrorContext::detail(format!(
                            "跨 actor revert 需要 owner 权限：目标是 {} 的原子",
                            target.actor
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
            AtomKind::DeclareHead => {
                self.validate_declare_head(atom, commit.state)?;
            }
            AtomKind::CreateCheckpoint | AtomKind::Checkpoint => {
                if let Some(anchor) = crate::atom::payload_u64(&atom.payload, "anchor_seq") {
                    if anchor > self.head_seq() {
                        return Err(YanshiError::new(
                            ErrorCode::InvalidArgument,
                            ErrorContext::detail(format!(
                                "检查点锚定 seq {anchor} 超过当前 head {}",
                                self.head_seq()
                            )),
                        )
                        .with_atom(atom.id.clone()));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `declare_head` 的 base 必须指向**已存在且不晚于当前 head** 的原子或检查点，
    fn validate_declare_head(&self, atom: &Atom, state: &DocumentState) -> Result<()> {
        let base = match crate::fold::parse_head_base(&atom.payload) {
            Ok(base) => base,
            Err(error) => return Err(error.with_atom(atom.id.clone())),
        };
        match base {
            HeadBase::Atom(atom_id) => {
                let Some(target) = self.get(&atom_id) else {
                    return Err(YanshiError::new(
                        ErrorCode::ReferenceNotFound,
                        ErrorContext::detail(format!(
                            "declare_head 的 base 原子 {atom_id} 不在日志中"
                        )),
                    )
                    .with_atom(atom.id.clone()));
                };
                if target.seq > self.head_seq() {
                    return Err(YanshiError::new(
                        ErrorCode::InvalidArgument,
                        ErrorContext::detail(format!(
                            "declare_head 的 base 原子 seq {} 晚于当前 head {}",
                            target.seq,
                            self.head_seq()
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
            HeadBase::Checkpoint(checkpoint_id) => {
                let anchor =
                    crate::seq::checkpoint_anchor_seq(self, &checkpoint_id, self.head_seq())
                        .or_else(|| {
                            state
                                .checkpoints
                                .get(&checkpoint_id)
                                .map(|checkpoint| checkpoint.anchor_seq)
                        })
                        .ok_or_else(|| {
                            YanshiError::new(
                                ErrorCode::ReferenceNotFound,
                                ErrorContext::detail(format!("检查点 {checkpoint_id} 不存在")),
                            )
                            .with_atom(atom.id.clone())
                        })?;
                if anchor > self.head_seq() {
                    return Err(YanshiError::new(
                        ErrorCode::InvalidArgument,
                        ErrorContext::detail(format!(
                            "检查点锚定 seq {anchor} 晚于当前 head {}",
                            self.head_seq()
                        )),
                    )
                    .with_atom(atom.id.clone()));
                }
            }
        }
        Ok(())
    }

    fn validate_conflict(&self, atom: &Atom) -> Result<()> {
        if !is_sampling_replace(atom) {
            return Ok(());
        }
        let candidates: Vec<&Atom> = self.concurrent_window(atom).collect();
        if let Some(info) = find_conflict(&candidates, atom) {
            return Err(info.to_error());
        }
        Ok(())
    }

    /// 并发窗口：`parents` 所指向 head 之后的原子（离线重连时 parents 可能落后）。
    fn concurrent_window<'a>(&'a self, atom: &'a Atom) -> impl Iterator<Item = &'a Atom> + 'a {
        let parents_head = atom
            .parents
            .iter()
            .filter_map(|parent| self.seq_of(parent))
            .max()
            .unwrap_or(0);
        let base = parents_head.max(self.head_seq().saturating_sub(CONFLICT_WINDOW_ATOMS));
        let start = self.atoms.partition_point(|existing| existing.seq <= base);
        self.atoms[start..]
            .iter()
            .filter(move |existing| existing.id != atom.id)
    }

    /// 日志长度。
    pub fn len(&self) -> usize {
        self.atoms.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.atoms.is_empty()
    }

    /// **把 `next_seq` 至少推到 `seq`** ✓（第 752 轮；台账三百三十的**正确修法**）
    pub fn bump_next_seq_at_least(&mut self, seq: Seq) {
        if self.next_seq <= seq {
            self.next_seq = seq + 1;
        }
    }

    /// 下一个待分配的 seq。
    pub fn next_seq(&self) -> Seq {
        self.next_seq
    }

    /// 当前 head seq（空日志为 0）。
    pub fn head_seq(&self) -> Seq {
        self.atoms
            .last()
            .map(|a| a.seq)
            .unwrap_or_else(|| self.next_seq.saturating_sub(1))
    }

    /// 当前 head 原子。
    pub fn head_atom(&self) -> Option<&Atom> {
        self.atoms.last()
    }

    /// 按 id 取原子。
    pub fn get(&self, id: &str) -> Option<&Atom> {
        self.by_id.get(id).map(|index| &self.atoms[*index])
    }

    /// 按 id 取权威 seq。
    pub fn seq_of(&self, id: &str) -> Option<Seq> {
        self.by_id.get(id).map(|index| self.atoms[*index].seq)
    }

    /// 按 seq 取原子。
    pub fn by_seq(&self, seq: Seq) -> Option<&Atom> {
        if seq == 0 {
            return None;
        }
        let index = self.atoms.partition_point(|atom| atom.seq < seq);
        self.atoms.get(index).filter(|atom| atom.seq == seq)
    }

    /// 全部原子（seq 升序）。
    pub fn atoms(&self) -> &[Atom] {
        &self.atoms
    }

    /// 迭代器（seq 升序）。
    pub fn iter(&self) -> std::slice::Iter<'_, Atom> {
        self.atoms.iter()
    }

    /// `(after, upto]` 区间：`A_n := H_n.seq < seq ≤ n`（设计文档 5.5）。
    pub fn range_exclusive_inclusive(&self, after: Seq, upto: Seq) -> &[Atom] {
        let start = self.atoms.partition_point(|a| a.seq <= after);
        let end = self.atoms.partition_point(|a| a.seq <= upto);
        &self.atoms[start..end]
    }

    /// `seq ≤ upto` 的全部原子。
    pub fn atoms_upto(&self, upto: Seq) -> &[Atom] {
        let end = self.atoms.partition_point(|a| a.seq <= upto);
        &self.atoms[..end]
    }

    /// `seq ≤ upto` 中最近一次 `declare_head` 原子（设计文档 5.5 的 `H_n`）。
    pub fn last_declare_head_upto(&self, upto: Seq) -> Option<&Atom> {
        self.atoms_upto(upto)
            .iter()
            .rev()
            .find(|a| a.kind == AtomKind::DeclareHead)
    }

    /// 全部 `declare_head` 原子。
    pub fn declare_heads(&self) -> impl Iterator<Item = &Atom> {
        self.atoms
            .iter()
            .filter(|a| a.kind == AtomKind::DeclareHead)
    }

    /// 指定类型的全部原子。
    pub fn atoms_of_kind(&self, kind: AtomKind) -> impl Iterator<Item = &Atom> {
        self.atoms.iter().filter(move |a| a.kind == kind)
    }

    /// 某变更集的原子。
    pub fn changeset_atoms(&self, changeset_id: &str) -> Vec<&Atom> {
        self.atoms
            .iter()
            .filter(|a| a.changeset_id.as_deref() == Some(changeset_id))
            .collect()
    }

    /// **GC 根集的 blob 部分 = 全日志原子引用闭包**（设计文档 6.3 / 原则 21）。
    pub fn blob_roots(&self) -> BTreeSet<BlobHash> {
        let mut roots = BTreeSet::new();
        self.collect_blob_roots_since(0, &mut roots);
        roots
    }

    /// 增量收集 `seq > after_seq` 的原子引用的 blob，避免每次提交后 O(N) 全扫。
    pub fn collect_blob_roots_since(&self, after_seq: u64, out: &mut BTreeSet<BlobHash>) {
        if after_seq == 0 {
            for atom in &self.atoms {
                atom.collect_blob_refs(out);
            }
            return;
        }
        let start = self.atoms.partition_point(|a| a.seq <= after_seq);
        for atom in &self.atoms[start..] {
            atom.collect_blob_refs(out);
        }
    }

    /// 引用了指定 blob 的原子（可观测性与排障用）。
    pub fn atoms_referencing_blob(&self, hash: &BlobHash) -> Vec<&Atom> {
        self.atoms
            .iter()
            .filter(|a| a.references_blob(hash))
            .collect()
    }
}

fn check_object_exists(
    state: &DocumentState,
    atom_id: &str,
    object_id: &str,
    kind: AtomKind,
) -> Result<()> {
    match state.objects.get(object_id) {
        None => Err(
            crate::error::missing_reference("对象", object_id, state.objects.keys())
                .with_atom(atom_id.to_owned())
                .with_object(object_id.to_owned()),
        ),
        Some(object) if object.is_deleted() => Err(YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("对象 {object_id} 已被 tombstone，{kind} 被拒绝")),
        )
        .with_atom(atom_id.to_owned())
        .with_object(object_id.to_owned())),
        Some(_) => Ok(()),
    }
}

fn check_layer_exists(
    state: &DocumentState,
    atom_id: &str,
    layer_id: &str,
    kind: AtomKind,
) -> Result<()> {
    match state.layers.get(layer_id) {
        None => Err(crate::error::missing_reference(
            "图层",
            layer_id,
            state.layers.keys().filter(|id| state.layer_alive(id)),
        )
        .with_atom(atom_id.to_owned())
        .with_layer(layer_id.to_owned())),
        Some(layer) if layer.is_deleted() => Err(YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("图层 {layer_id} 已删除，{kind} 被拒绝")),
        )
        .with_atom(atom_id.to_owned())
        .with_layer(layer_id.to_owned())),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod log_tests;
