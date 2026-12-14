//! 几何 / 结构双 dirty 传播（设计文档 6.6 / 8.4）。

use crate::object::{layer_bbox, object_bbox, object_bbox_in};
use crate::tile::{TileGrid, TileKey};
use serde_json::Value;
use std::collections::{BTreeSet, VecDeque};
use yanshi_core::{Atom, AtomKind, AtomLog, Bbox, DocumentState, ObjectId, ObjectType};

/// dirty 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirtyKind {
    /// 无变化。
    None,
    /// 几何 dirty：只有 bbox 内的像素需要重算。
    Geometry,
    /// 结构 dirty：依赖闭包内所有对象的 bbox 需要重算。
    Structure,
    /// 全量失效（求值起点跳变等）。
    Full,
}

impl DirtyKind {
    /// 稳定字符串名（错误/响应里对外暴露）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Geometry => "geometry",
            Self::Structure => "structure",
            Self::Full => "full",
        }
    }
}

/// dirty 集合。
#[derive(Debug, Clone, PartialEq)]
pub struct DirtySet {
    /// 类型。
    pub kind: DirtyKind,
    /// 受影响的对象（结构 dirty 时非空）。
    pub objects: BTreeSet<ObjectId>,
    /// 受影响的文档区域（几何 dirty 或结构闭包的 bbox 并集）。
    pub bbox: Option<Bbox>,
    /// 触发原因（可观测性）。
    pub reason: String,
}

impl DirtySet {
    /// 无变化。
    pub fn none() -> Self {
        Self {
            kind: DirtyKind::None,
            objects: BTreeSet::new(),
            bbox: None,
            reason: "no-op".to_owned(),
        }
    }

    /// 全量失效。
    pub fn full(reason: impl Into<String>) -> Self {
        Self {
            kind: DirtyKind::Full,
            objects: BTreeSet::new(),
            bbox: None,
            reason: reason.into(),
        }
    }

    /// 几何 dirty。
    pub fn geometry(bbox: Bbox, reason: impl Into<String>) -> Self {
        Self {
            kind: DirtyKind::Geometry,
            objects: BTreeSet::new(),
            bbox: Some(bbox),
            reason: reason.into(),
        }
    }

    /// 结构 dirty（对象闭包 + bbox）。
    pub fn structure(
        objects: BTreeSet<ObjectId>,
        bbox: Option<Bbox>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            kind: DirtyKind::Structure,
            objects,
            bbox,
            reason: reason.into(),
        }
    }

    /// 是否全量失效。
    pub fn is_full(&self) -> bool {
        self.kind == DirtyKind::Full
    }

    /// 是否无需失效。
    pub fn is_none(&self) -> bool {
        self.kind == DirtyKind::None
    }

    /// 合并两个 dirty（取更保守者）。
    pub fn union(self, other: DirtySet) -> DirtySet {
        let kind = match (self.kind, other.kind) {
            (DirtyKind::Full, _) | (_, DirtyKind::Full) => DirtyKind::Full,
            (DirtyKind::Structure, _) | (_, DirtyKind::Structure) => DirtyKind::Structure,
            (DirtyKind::Geometry, _) | (_, DirtyKind::Geometry) => DirtyKind::Geometry,
            _ => DirtyKind::None,
        };
        let mut objects = self.objects;
        objects.extend(other.objects);
        let bbox = match (self.bbox, other.bbox) {
            (Some(a), Some(b)) => Some(a.union(&b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        DirtySet {
            kind: if kind == DirtyKind::Full {
                DirtyKind::Full
            } else {
                kind
            },
            objects,
            bbox,
            reason: format!("{} + {}", self.reason, other.reason),
        }
    }

    /// 覆盖整个文档（保守失效）。
    pub fn whole_document(state: &DocumentState, reason: impl Into<String>) -> Self {
        Self {
            kind: DirtyKind::Full,
            objects: BTreeSet::new(),
            bbox: Some(Bbox::new(0.0, 0.0, state.width as f64, state.height as f64)),
            reason: reason.into(),
        }
    }
}

const STRUCTURE_PROPERTIES: [&str; 6] = [
    "z_index", "visible", "layer_id", "mask_id", "style_id", "type",
];

const GEOMETRY_KINDS: [AtomKind; 8] = [
    AtomKind::DrawStroke,
    AtomKind::DrawShape,
    AtomKind::DrawText,
    AtomKind::Fill,
    AtomKind::Erase,
    AtomKind::Retouch,
    AtomKind::Liquify,
    AtomKind::ImportImage,
];

/// 依据原子规划失效范围（设计文档 6.6）。
pub fn plan_dirty(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    atom: &Atom,
) -> DirtySet {
    match atom.kind {
        AtomKind::Comment
        | AtomKind::Suggest
        | AtomKind::AcceptSuggestion
        | AtomKind::RejectSuggestion
        | AtomKind::Tag
        | AtomKind::CreateCheckpoint
        | AtomKind::Checkpoint => DirtySet::none(),
        AtomKind::DeclareHead => {
            DirtySet::full("declare_head 求值起点跳变，全量 tile 失效（5.5/6.5）")
        }
        AtomKind::Revert | AtomKind::Reapply => DirtySet::full(format!(
            "{} 改变有效集，按结构 dirty 保守全量失效",
            atom.kind
        )),
        AtomKind::CreateDocument => DirtySet::none(),
        AtomKind::CreateLayer => {
            let layer_id = atom.layer_id();
            let has_objects = layer_id.is_some_and(|id| {
                state
                    .objects
                    .values()
                    .any(|object| object.deleted_by.is_none() && object.layer_id == id)
            });
            if has_objects {
                DirtySet::whole_document(state, "create_layer 覆盖了已有对象")
            } else {
                DirtySet::none()
            }
        }
        AtomKind::ReorderLayers => {
            DirtySet::whole_document(state, format!("{} 改变图层结构", atom.kind))
        }
        AtomKind::ReorderObjects => {
            DirtySet::whole_document(state, format!("{} 改变图层内对象结构", atom.kind))
        }
        AtomKind::CreateSelection => {
            DirtySet::whole_document(state, "create_selection 改变后续对象的渲染范围")
        }
        AtomKind::CreateMask | AtomKind::CreateStyle => DirtySet::none(),
        AtomKind::Tombstone
            if atom.payload.get("selection_id").is_some()
                || atom.payload.get("mask_id").is_some()
                || atom.payload.get("style_id").is_some() =>
        {
            DirtySet::whole_document(state, "tombstone 删除选区/蒙版/风格")
        }
        AtomKind::CreateObject => {
            let object_type = atom
                .object_id()
                .and_then(|object_id| state.objects.get(object_id))
                .map(|object| object.object_type);
            match object_type {
                Some(ObjectType::Adjustment) | Some(ObjectType::Filter) => {
                    dirty_for_layer(state, atom.layer_id(), format!("{} 影响整层", atom.kind))
                }
                Some(ObjectType::Instance) | Some(ObjectType::Group) => {
                    DirtySet::whole_document(state, "实例/组引用作用范围未知")
                }
                _ => dirty_for_object(state, previous, atom, "创建对象"),
            }
        }
        AtomKind::Tombstone => dirty_for_tombstone(state, previous, atom),
        AtomKind::SetProperty => dirty_for_property(state, previous, atom),
        AtomKind::Move | AtomKind::Transform | AtomKind::Supersede => {
            dirty_for_object(state, previous, atom, "结构/几何修改")
        }
        AtomKind::BakeLayer => {
            DirtySet::whole_document(state, "bake_layer 替换整层图元（基底 Blob 换新）")
        }
        AtomKind::BakeDocument => {
            DirtySet::whole_document(state, "bake_document 逐层替换图元（各层基底 Blob 换新）")
        }
        AtomKind::SetBackground => DirtySet::whole_document(state, "set_background 改变文档底色"),
        AtomKind::ResizeCanvasBounds
        | AtomKind::ScaleCanvas
        | AtomKind::RotateCanvas
        | AtomKind::FlipCanvas
        | AtomKind::CropCanvas
        | AtomKind::ExtendCanvas => {
            DirtySet::whole_document(state, "几何操作改变画布尺寸与全部对象变换")
        }
        kind if GEOMETRY_KINDS.contains(&kind) => {
            if atom.object_id().is_some() {
                dirty_for_object(state, previous, atom, "几何修改")
            } else if let Some(region) = exact_bitmap_region(&atom.payload) {
                DirtySet::geometry(region, format!("{kind} 精确区域"))
            } else {
                dirty_for_layer(state, atom.layer_id(), format!("{kind} 影响整层"))
            }
        }
        _ => DirtySet::none(),
    }
}

/// 结合日志规划失效范围：`revert` / `reapply` 会尽量归约到目标原子的 dirty。
pub fn plan_dirty_with_log(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    log: &AtomLog,
    atom: &Atom,
) -> DirtySet {
    if !matches!(atom.kind, AtomKind::Revert | AtomKind::Reapply) {
        return plan_dirty(state, previous, atom);
    }
    let mut current = atom;
    let mut hops = 0usize;
    loop {
        let Some(target_id) = current.target_atom() else {
            return DirtySet::full("revert/reapply 缺少 target");
        };
        let Some(target) = log.get(target_id) else {
            return DirtySet::full(format!("revert 目标 {target_id} 不在日志中"));
        };
        if target.kind == AtomKind::DeclareHead {
            return DirtySet::full("撤销 declare_head 起点变化，全量失效");
        }
        if !matches!(target.kind, AtomKind::Revert | AtomKind::Reapply) {
            return amplify_revert(plan_dirty(state, previous, target), hops + 1, target.kind);
        }
        hops += 1;
        if hops > MAX_REVERT_DEPTH {
            return DirtySet::full(format!(
                "撤销链超过 {MAX_REVERT_DEPTH} 层（疑似成环）⇒ 全量失效"
            ));
        }
        current = target;
    }
}

/// 折叠前捕获的轻量前态脏区快照：只保留计算旧包围盒与反向依赖所需的最小数据，
/// 消除 `Move` / `Transform` / `SetProperty` / `Tombstone` / `Revert` / `Reapply` 上的整份 `DocumentState::clone()`。
#[derive(Debug, Clone, Default)]
pub enum PreviousDirtySnapshot {
    /// 无需前态（或目标原子不读取前态）。
    #[default]
    None,
    /// 单对象几何/非结构属性修改前快照。
    Object {
        /// 目标对象 ID。
        object_id: ObjectId,
        /// 前态中经 `object_bbox_in` 计算的包围盒。
        old_bbox_in: Option<Bbox>,
        /// 前态中经 `object_bbox` 计算的原始包围盒（对象删除分支用）。
        old_bbox_raw: Option<Bbox>,
        /// 前态中反向依赖实例的并集包围盒。
        old_dependents_bbox: Option<Bbox>,
        /// 前态中引用该对象作为 path 蒙版的宿主图层并集包围盒。
        old_mask_host_bbox: Option<Bbox>,
    },
    /// 对象 tombstone 前快照。
    ObjectTombstone {
        /// 目标对象 ID。
        object_id: ObjectId,
        /// 对象前态所属图层 ID。
        layer_id: Option<String>,
        /// 对象前态包围盒。
        bbox: Option<Bbox>,
        /// 前态中引用该对象作为 path 蒙版的宿主图层内对象集合。
        mask_host_objects: BTreeSet<ObjectId>,
        /// 前态中蒙版宿主图层的并集包围盒。
        mask_host_bbox: Option<Bbox>,
    },
    /// 图层 tombstone 前快照。
    LayerTombstone {
        /// 目标图层 ID。
        layer_id: String,
        /// 前态中该图层的对象 ID 集合。
        objects: BTreeSet<ObjectId>,
        /// 前态中该图层对象的并集包围盒。
        bbox: Option<Bbox>,
    },
    /// 结构属性变更前快照（记录目标及其前态闭包对象的旧包围盒）。
    StructureProperty {
        /// 前态中相关对象的包围盒映射。
        bboxes: std::collections::HashMap<ObjectId, Bbox>,
    },
}

impl PreviousDirtySnapshot {
    /// 在折叠 `atom` 之前，按原子类型与日志解包结果轻量捕获所需的最小前态信息。
    pub fn capture(state: &DocumentState, log: &AtomLog, atom: &Atom) -> Self {
        let effective = if matches!(atom.kind, AtomKind::Revert | AtomKind::Reapply) {
            let mut current = atom;
            let mut hops = 0usize;
            loop {
                let Some(target_id) = current.target_atom() else {
                    return Self::None;
                };
                let Some(target) = log.get(target_id) else {
                    return Self::None;
                };
                if target.kind == AtomKind::DeclareHead {
                    return Self::None;
                }
                if !matches!(target.kind, AtomKind::Revert | AtomKind::Reapply) {
                    break target;
                }
                hops += 1;
                if hops > MAX_REVERT_DEPTH {
                    return Self::None;
                }
                current = target;
            }
        } else {
            atom
        };

        match effective.kind {
            AtomKind::CreateObject | AtomKind::Move | AtomKind::Transform | AtomKind::Supersede => {
                Self::capture_object(state, effective)
            }
            kind if GEOMETRY_KINDS.contains(&kind) => Self::capture_object(state, effective),
            AtomKind::Tombstone
                if effective.payload.get("selection_id").is_none()
                    && effective.payload.get("mask_id").is_none()
                    && effective.payload.get("style_id").is_none() =>
            {
                if let Some(object_id) = effective.object_id() {
                    let prev_obj = state.objects.get(object_id);
                    let layer_id = prev_obj.map(|o| o.layer_id.clone());
                    let bbox = prev_obj.and_then(object_bbox);
                    let mut mask_host_objects = BTreeSet::new();
                    let mut mask_host_bbox: Option<Bbox> = None;
                    if !state.masks.is_empty() {
                        for host in mask_host_layers_of(state, object_id) {
                            for hosted in state.objects_in_layer(&host) {
                                mask_host_objects.insert(hosted.id.clone());
                                if let Some(candidate) = object_bbox(hosted) {
                                    mask_host_bbox = Some(match mask_host_bbox {
                                        Some(cur) => cur.union(&candidate),
                                        None => candidate,
                                    });
                                }
                            }
                            if let Some(bounds) = layer_bbox(state, &host) {
                                mask_host_bbox = Some(match mask_host_bbox {
                                    Some(cur) => cur.union(&bounds),
                                    None => bounds,
                                });
                            }
                        }
                    }
                    Self::ObjectTombstone {
                        object_id: object_id.to_owned(),
                        layer_id,
                        bbox,
                        mask_host_objects,
                        mask_host_bbox,
                    }
                } else if let Some(layer_id) = effective.layer_id() {
                    let mut objects = BTreeSet::new();
                    let mut bbox: Option<Bbox> = None;
                    for object in state.objects.values() {
                        if object.layer_id == layer_id {
                            objects.insert(object.id.clone());
                            if let Some(b) = object_bbox(object) {
                                bbox = Some(match bbox {
                                    Some(cur) => cur.union(&b),
                                    None => b,
                                });
                            }
                        }
                    }
                    Self::LayerTombstone {
                        layer_id: layer_id.to_owned(),
                        objects,
                        bbox,
                    }
                } else {
                    Self::None
                }
            }
            AtomKind::SetProperty => {
                let key = effective
                    .payload
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !STRUCTURE_PROPERTIES.contains(&key) {
                    Self::capture_object(state, effective)
                } else if key == "layer_id" {
                    Self::None
                } else if let Some(object_id) = effective.object_id() {
                    let seeds: BTreeSet<ObjectId> = std::iter::once(object_id.to_owned()).collect();
                    let closure = structure_closure(state, &seeds);
                    let mut bboxes = std::collections::HashMap::with_capacity(closure.len());
                    for id in closure {
                        if let Some(b) = state.objects.get(&id).and_then(object_bbox) {
                            bboxes.insert(id, b);
                        }
                    }
                    Self::StructureProperty { bboxes }
                } else {
                    Self::None
                }
            }
            _ => Self::None,
        }
    }

    fn capture_object(state: &DocumentState, atom: &Atom) -> Self {
        let Some(object_id) = atom.object_id() else {
            return Self::None;
        };
        let old_obj = state.objects.get(object_id);
        let old_bbox_in = old_obj.and_then(|old| object_bbox_in(state, old));
        let old_bbox_raw = old_obj.and_then(object_bbox);
        let mut old_dependents_bbox: Option<Bbox> = None;
        for dep in dependents_of(state, object_id) {
            if let Some(b) = state
                .objects
                .get(&dep)
                .and_then(|o| object_bbox_in(state, o))
            {
                old_dependents_bbox = Some(match old_dependents_bbox {
                    Some(cur) => union_bbox(cur, b),
                    None => b,
                });
            }
        }
        let old_mask_host_bbox = mask_host_bbox(state, object_id);
        Self::Object {
            object_id: object_id.to_owned(),
            old_bbox_in,
            old_bbox_raw,
            old_dependents_bbox,
            old_mask_host_bbox,
        }
    }
}

/// 结合日志与轻量前态快照规划失效范围（与 [`plan_dirty_with_log`] 等价，但无需克隆整份 `DocumentState`）。
pub fn plan_dirty_with_snapshot(
    state: &DocumentState,
    previous: &PreviousDirtySnapshot,
    log: &AtomLog,
    atom: &Atom,
) -> DirtySet {
    if !matches!(atom.kind, AtomKind::Revert | AtomKind::Reapply) {
        return plan_dirty_snap(state, previous, atom);
    }
    let mut current = atom;
    let mut hops = 0usize;
    loop {
        let Some(target_id) = current.target_atom() else {
            return DirtySet::full("revert/reapply 缺少 target");
        };
        let Some(target) = log.get(target_id) else {
            return DirtySet::full(format!("revert 目标 {target_id} 不在日志中"));
        };
        if target.kind == AtomKind::DeclareHead {
            return DirtySet::full("撤销 declare_head 起点变化，全量失效");
        }
        if !matches!(target.kind, AtomKind::Revert | AtomKind::Reapply) {
            return amplify_revert(
                plan_dirty_snap(state, previous, target),
                hops + 1,
                target.kind,
            );
        }
        hops += 1;
        if hops > MAX_REVERT_DEPTH {
            return DirtySet::full(format!(
                "撤销链超过 {MAX_REVERT_DEPTH} 层（疑似成环）⇒ 全量失效"
            ));
        }
        current = target;
    }
}

fn plan_dirty_snap(
    state: &DocumentState,
    previous: &PreviousDirtySnapshot,
    atom: &Atom,
) -> DirtySet {
    match atom.kind {
        AtomKind::CreateObject => {
            let object_type = atom
                .object_id()
                .and_then(|object_id| state.objects.get(object_id))
                .map(|object| object.object_type);
            match object_type {
                Some(ObjectType::Adjustment) | Some(ObjectType::Filter) => {
                    dirty_for_layer(state, atom.layer_id(), format!("{} 影响整层", atom.kind))
                }
                Some(ObjectType::Instance) | Some(ObjectType::Group) => {
                    DirtySet::whole_document(state, "实例/组引用作用范围未知")
                }
                _ => dirty_for_object_snap(state, previous, atom, "创建对象"),
            }
        }
        AtomKind::Tombstone
            if atom.payload.get("selection_id").is_none()
                && atom.payload.get("mask_id").is_none()
                && atom.payload.get("style_id").is_none() =>
        {
            dirty_for_tombstone_snap(state, previous, atom)
        }
        AtomKind::SetProperty => dirty_for_property_snap(state, previous, atom),
        AtomKind::Move | AtomKind::Transform | AtomKind::Supersede => {
            dirty_for_object_snap(state, previous, atom, "结构/几何修改")
        }
        kind if GEOMETRY_KINDS.contains(&kind) => {
            if atom.object_id().is_some() {
                dirty_for_object_snap(state, previous, atom, "几何修改")
            } else if let Some(region) = exact_bitmap_region(&atom.payload) {
                DirtySet::geometry(region, format!("{kind} 精确区域"))
            } else {
                dirty_for_layer(state, atom.layer_id(), format!("{kind} 影响整层"))
            }
        }
        _ => plan_dirty(state, None, atom),
    }
}

fn dirty_for_object_snap(
    state: &DocumentState,
    previous: &PreviousDirtySnapshot,
    atom: &Atom,
    reason: impl Into<String>,
) -> DirtySet {
    let reason = reason.into();
    let Some(object_id) = atom.object_id() else {
        return dirty_for_layer(state, atom.layer_id(), reason);
    };
    let snap = match previous {
        PreviousDirtySnapshot::Object {
            object_id: snap_id,
            old_bbox_in,
            old_bbox_raw,
            old_dependents_bbox,
            old_mask_host_bbox,
        } if snap_id == object_id => Some((
            *old_bbox_in,
            *old_bbox_raw,
            *old_dependents_bbox,
            *old_mask_host_bbox,
        )),
        _ => None,
    };
    if let Some(object) = state.objects.get(object_id) {
        if let Some(bbox) = object_bbox_in(state, object) {
            if bbox.w > 0.0 && bbox.h > 0.0 {
                let old_bbox = snap.and_then(|(b, _, _, _)| b);
                let mut union = old_bbox.map(|old| union_bbox(old, bbox)).unwrap_or(bbox);
                for dependent in dependents_of(state, object_id) {
                    if let Some(b) = state
                        .objects
                        .get(&dependent)
                        .and_then(|o| object_bbox_in(state, o))
                    {
                        union = union_bbox(union, b);
                    }
                }
                if let Some(dep_b) = snap.and_then(|(_, _, d, _)| d) {
                    union = union_bbox(union, dep_b);
                }
                if let Some(host_bbox) = mask_host_bbox(state, object_id) {
                    union = union_bbox(union, host_bbox);
                }
                if let Some(host_bbox) = snap.and_then(|(_, _, _, m)| m) {
                    union = union_bbox(union, host_bbox);
                }
                return DirtySet::geometry(
                    union,
                    format!(
                        "{reason}: {object_id}{}",
                        if union != bbox {
                            "（含旧位置）"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }
        return dirty_for_layer(
            state,
            Some(object.layer_id.as_str()),
            format!("{reason}: {object_id} 包围盒未知"),
        );
    }
    if let Some(bbox) = snap.and_then(|(b_in, raw, _, _)| b_in.or(raw)) {
        let mut union = bbox;
        if let Some(host_bbox) = mask_host_bbox(state, object_id) {
            union = union_bbox(union, host_bbox);
        }
        if let Some(host_bbox) = snap.and_then(|(_, _, _, m)| m) {
            union = union_bbox(union, host_bbox);
        }
        return DirtySet::geometry(union, format!("{reason}: {object_id} 已删除"));
    }
    DirtySet::whole_document(state, format!("{reason}: {object_id} 状态中不存在"))
}

fn dirty_for_tombstone_snap(
    state: &DocumentState,
    previous: &PreviousDirtySnapshot,
    atom: &Atom,
) -> DirtySet {
    if let Some(object_id) = atom.object_id() {
        let snap = match previous {
            PreviousDirtySnapshot::ObjectTombstone {
                object_id: snap_id,
                layer_id,
                bbox,
                mask_host_objects,
                mask_host_bbox,
            } if snap_id == object_id => Some((
                layer_id.as_deref(),
                *bbox,
                mask_host_objects,
                *mask_host_bbox,
            )),
            _ => None,
        };
        let layer_id = snap
            .and_then(|(lid, _, _, _)| lid.map(str::to_owned))
            .or_else(|| {
                state
                    .objects
                    .get(object_id)
                    .map(|object| object.layer_id.clone())
            });
        let mut objects: BTreeSet<ObjectId> = std::iter::once(object_id.to_owned()).collect();
        let mut bbox: Option<Bbox> = snap
            .and_then(|(_, b, _, _)| b)
            .or_else(|| state.objects.get(object_id).and_then(object_bbox));
        if let Some(layer_id) = &layer_id {
            for sibling in state.objects_in_layer(layer_id) {
                objects.insert(sibling.id.clone());
                if let Some(candidate) = object_bbox(sibling) {
                    bbox = Some(match bbox {
                        Some(current) => current.union(&candidate),
                        None => candidate,
                    });
                }
            }
            if let Some(layer_bounds) = layer_bbox(state, layer_id) {
                bbox = Some(match bbox {
                    Some(current) => current.union(&layer_bounds),
                    None => layer_bounds,
                });
            }
        }
        if !state.masks.is_empty() {
            for host in mask_host_layers_of(state, object_id) {
                for hosted in state.objects_in_layer(&host) {
                    objects.insert(hosted.id.clone());
                    if let Some(candidate) = object_bbox(hosted) {
                        bbox = Some(match bbox {
                            Some(current) => current.union(&candidate),
                            None => candidate,
                        });
                    }
                }
                if let Some(bounds) = layer_bbox(state, &host) {
                    bbox = Some(match bbox {
                        Some(current) => current.union(&bounds),
                        None => bounds,
                    });
                }
            }
        }
        if let Some((_, _, host_objs, host_bbox)) = snap {
            objects.extend(host_objs.iter().cloned());
            if let Some(bounds) = host_bbox {
                bbox = Some(match bbox {
                    Some(current) => current.union(&bounds),
                    None => bounds,
                });
            }
        }
        DirtySet::structure(objects, bbox, "tombstone 影响整层")
    } else if let Some(layer_id) = atom.layer_id() {
        let dirty = dirty_for_layer(state, Some(layer_id), "图层 tombstone".to_owned());
        if let PreviousDirtySnapshot::LayerTombstone {
            layer_id: snap_lid,
            objects,
            bbox,
        } = previous
        {
            if snap_lid == layer_id {
                return dirty.union(DirtySet::structure(
                    objects.clone(),
                    *bbox,
                    "图层 tombstone（变更前）",
                ));
            }
        }
        dirty
    } else {
        DirtySet::none()
    }
}

fn dirty_for_property_snap(
    state: &DocumentState,
    previous: &PreviousDirtySnapshot,
    atom: &Atom,
) -> DirtySet {
    let key = atom
        .payload
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if (atom.object_id().is_none() && matches!(key, "name" | "locked"))
        || (atom.object_id().is_some() && key == "locked")
    {
        return DirtySet::none();
    }
    let structural = STRUCTURE_PROPERTIES.contains(&key);
    if !structural {
        return if atom.object_id().is_some() {
            dirty_for_object_snap(state, previous, atom, "属性修改")
        } else {
            dirty_for_layer(state, atom.layer_id(), format!("属性修改 {key}"))
        };
    }
    if key == "layer_id" && atom.object_id().is_some() {
        return DirtySet::whole_document(state, "图层归属变更 layer_id");
    }
    match atom.object_id() {
        Some(object_id) => {
            let seeds: BTreeSet<ObjectId> = std::iter::once(object_id.to_owned()).collect();
            let closure = structure_closure(state, &seeds);
            let prev_bboxes = match previous {
                PreviousDirtySnapshot::StructureProperty { bboxes } => Some(bboxes),
                _ => None,
            };
            let mut bbox: Option<Bbox> = None;
            for id in &closure {
                let from_state = state.objects.get(id).and_then(object_bbox);
                let from_previous = prev_bboxes.and_then(|map| map.get(id).copied());
                if let Some(candidate) = from_state.or(from_previous) {
                    bbox = Some(match bbox {
                        Some(current) => current.union(&candidate),
                        None => candidate,
                    });
                }
            }
            if bbox.is_none() {
                return DirtySet::whole_document(state, format!("结构属性 {key} 无几何线索"));
            }
            DirtySet::structure(closure, bbox, format!("结构属性 {key}"))
        }
        None => {
            let layer_id = atom.layer_id();
            let mut dirty = dirty_for_layer(state, layer_id, format!("结构属性 {key}"));
            if key == "parent_id" || key == "layer_id" {
                dirty = DirtySet::whole_document(state, format!("图层归属变更 {key}"));
            }
            dirty
        }
    }
}

/// `revert`／`reapply` 链的最大解包层数 ✓（2026-10-28，审计 Batch 2）。
pub const MAX_REVERT_DEPTH: usize = 64;

fn amplify_revert(inner: DirtySet, hops: usize, target_kind: AtomKind) -> DirtySet {
    match inner.kind {
        DirtyKind::None => {
            if hops == 1 {
                DirtySet::full(format!("撤销 {target_kind} 无几何线索"))
            } else {
                DirtySet::full("撤销目标本身全量失效")
            }
        }
        DirtyKind::Geometry => {
            if hops == 1 {
                DirtySet::structure(BTreeSet::new(), inner.bbox, "撤销几何修改")
            } else {
                DirtySet::structure(BTreeSet::new(), inner.bbox, "撤销结构修改")
            }
        }
        DirtyKind::Structure => DirtySet::structure(inner.objects, inner.bbox, "撤销结构修改"),
        DirtyKind::Full => DirtySet::full("撤销目标本身全量失效"),
    }
}

fn union_bbox(a: yanshi_core::Bbox, b: yanshi_core::Bbox) -> yanshi_core::Bbox {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = (a.x + a.w).max(b.x + b.w);
    let bottom = (a.y + a.h).max(b.y + b.h);
    yanshi_core::Bbox::new(x, y, right - x, bottom - y)
}

fn dirty_for_object(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    atom: &Atom,
    reason: impl Into<String>,
) -> DirtySet {
    let reason = reason.into();
    let Some(object_id) = atom.object_id() else {
        return dirty_for_layer(state, atom.layer_id(), reason);
    };
    if let Some(object) = state.objects.get(object_id) {
        if let Some(bbox) = object_bbox_in(state, object) {
            if bbox.w > 0.0 && bbox.h > 0.0 {
                let old_bbox = previous.and_then(|previous_state| {
                    previous_state
                        .objects
                        .get(object_id)
                        .and_then(|old| object_bbox_in(previous_state, old))
                });
                let union = old_bbox.map(|old| union_bbox(old, bbox)).unwrap_or(bbox);
                let mut union = union;
                for dependent in dependents_of(state, object_id) {
                    if let Some(bbox) = state
                        .objects
                        .get(&dependent)
                        .and_then(|object| object_bbox_in(state, object))
                    {
                        union = union_bbox(union, bbox);
                    }
                }
                if let Some(previous) = previous {
                    for dependent in dependents_of(previous, object_id) {
                        if let Some(bbox) = previous
                            .objects
                            .get(&dependent)
                            .and_then(|object| object_bbox_in(previous, object))
                        {
                            union = union_bbox(union, bbox);
                        }
                    }
                }
                if let Some(host_bbox) = mask_host_bbox(state, object_id) {
                    union = union_bbox(union, host_bbox);
                }
                if let Some(previous) = previous {
                    if let Some(host_bbox) = mask_host_bbox(previous, object_id) {
                        union = union_bbox(union, host_bbox);
                    }
                }
                return DirtySet::geometry(
                    union,
                    format!(
                        "{reason}: {object_id}{}",
                        if union != bbox {
                            "（含旧位置）"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }
        return dirty_for_layer(
            state,
            Some(object.layer_id.as_str()),
            format!("{reason}: {object_id} 包围盒未知"),
        );
    }
    if let Some(previous) = previous {
        if let Some(object) = previous.objects.get(object_id) {
            if let Some(bbox) = object_bbox(object) {
                let mut union = bbox;
                if let Some(host_bbox) = mask_host_bbox(state, object_id) {
                    union = union_bbox(union, host_bbox);
                }
                if let Some(host_bbox) = mask_host_bbox(previous, object_id) {
                    union = union_bbox(union, host_bbox);
                }
                return DirtySet::geometry(union, format!("{reason}: {object_id} 已删除"));
            }
        }
    }
    DirtySet::whole_document(state, format!("{reason}: {object_id} 状态中不存在"))
}

/// **反向依赖** ✓：哪些对象在（传递地）引用 `object_id` 作为 master ✓（设计 544 的传播闭包 ✓）。
pub fn dependents_of(state: &DocumentState, object_id: &str) -> Vec<String> {
    let mut by_master: std::collections::HashMap<&str, Vec<&str>> =
        std::collections::HashMap::new();
    for candidate in state.objects.values() {
        if candidate.object_type != yanshi_core::ObjectType::Instance {
            continue;
        }
        let Some(master) = candidate
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        by_master
            .entry(master)
            .or_default()
            .push(candidate.id.as_str());
    }
    if !by_master.contains_key(object_id) {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut frontier: Vec<&str> = vec![object_id];
    let mut visited: std::collections::HashSet<&str> = std::collections::HashSet::new();
    visited.insert(object_id);
    for _ in 0..64 {
        if frontier.is_empty() {
            break;
        }
        let mut next: Vec<&str> = Vec::new();
        for &master in &frontier {
            if let Some(children) = by_master.get(master) {
                for &child in children {
                    if visited.insert(child) {
                        next.push(child);
                    }
                }
            }
        }
        if next.len() > 1 {
            next.sort_unstable();
        }
        for &id in &next {
            out.push(id.to_owned());
        }
        frontier = next;
    }
    out
}

fn mask_referenced_object(shape: &Value) -> Option<&str> {
    if shape.get("kind").and_then(Value::as_str) != Some("path") {
        return None;
    }
    shape.get("object_id").and_then(Value::as_str)
}

/// **反向依赖**：哪些图层挂着「以 `object_id` 为 path 源」的蒙版 ✓。
pub fn mask_host_layers_of(state: &DocumentState, object_id: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for layer in state.layers.values() {
        if layer.deleted_by.is_some() {
            continue;
        }
        let Some(mask_id) = layer.mask_id.as_deref() else {
            continue;
        };
        let Some(mask) = state.masks.get(mask_id) else {
            continue;
        };
        if mask.is_deleted() {
            continue;
        }
        if mask_referenced_object(&mask.shape) == Some(object_id) {
            hosts.push(layer.id.clone());
        }
    }
    hosts.sort();
    hosts
}

fn mask_host_bbox(state: &DocumentState, object_id: &str) -> Option<Bbox> {
    if state.masks.is_empty() {
        return None;
    }
    let mut acc: Option<Bbox> = None;
    for layer in state.layers.values() {
        if layer.deleted_by.is_some() {
            continue;
        }
        let Some(mask_id) = layer.mask_id.as_deref() else {
            continue;
        };
        let Some(mask) = state.masks.get(mask_id) else {
            continue;
        };
        if mask.is_deleted() || mask_referenced_object(&mask.shape) != Some(object_id) {
            continue;
        }
        if let Some(candidate) = layer_bbox(state, &layer.id) {
            acc = Some(match acc {
                Some(current) => current.union(&candidate),
                None => candidate,
            });
        }
    }
    acc
}

fn exact_bitmap_region(payload: &Value) -> Option<Bbox> {
    payload.get("bitmap")?;
    if payload.get("feather").is_some() {
        return None;
    }
    let region = payload.get("region")?;
    let number = |key: &str| region.get(key).and_then(Value::as_f64);
    match (number("x"), number("y"), number("w"), number("h")) {
        (Some(x), Some(y), Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(Bbox::new(x, y, w, h)),
        _ => None,
    }
}

fn dirty_for_layer(
    state: &DocumentState,
    layer_id: Option<&str>,
    reason: impl Into<String>,
) -> DirtySet {
    let reason = reason.into();
    let Some(layer_id) = layer_id else {
        return DirtySet::whole_document(state, reason);
    };
    let objects: BTreeSet<ObjectId> = state
        .objects_in_layer(layer_id)
        .iter()
        .map(|object| object.id.clone())
        .collect();
    let bbox = layer_bbox(state, layer_id);
    if objects.is_empty() && bbox.is_none() {
        DirtySet::none()
    } else {
        DirtySet::structure(objects, bbox, reason)
    }
}

fn dirty_for_tombstone(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    atom: &Atom,
) -> DirtySet {
    if let Some(object_id) = atom.object_id() {
        let layer_id = previous
            .and_then(|previous| previous.objects.get(object_id))
            .map(|object| object.layer_id.clone())
            .or_else(|| {
                state
                    .objects
                    .get(object_id)
                    .map(|object| object.layer_id.clone())
            });
        let mut objects: BTreeSet<ObjectId> = std::iter::once(object_id.to_owned()).collect();
        let mut bbox: Option<Bbox> = previous
            .and_then(|previous| previous.objects.get(object_id))
            .and_then(object_bbox)
            .or_else(|| state.objects.get(object_id).and_then(object_bbox));
        if let Some(layer_id) = &layer_id {
            for sibling in state.objects_in_layer(layer_id) {
                objects.insert(sibling.id.clone());
                if let Some(candidate) = object_bbox(sibling) {
                    bbox = Some(match bbox {
                        Some(current) => current.union(&candidate),
                        None => candidate,
                    });
                }
            }
            if let Some(layer_bounds) = layer_bbox(state, layer_id) {
                bbox = Some(match bbox {
                    Some(current) => current.union(&layer_bounds),
                    None => layer_bounds,
                });
            }
        }
        for source in [Some(state), previous].into_iter().flatten() {
            for host in mask_host_layers_of(source, object_id) {
                for hosted in source.objects_in_layer(&host) {
                    objects.insert(hosted.id.clone());
                    if let Some(candidate) = object_bbox(hosted) {
                        bbox = Some(match bbox {
                            Some(current) => current.union(&candidate),
                            None => candidate,
                        });
                    }
                }
                if let Some(bounds) = layer_bbox(source, &host) {
                    bbox = Some(match bbox {
                        Some(current) => current.union(&bounds),
                        None => bounds,
                    });
                }
            }
        }
        DirtySet::structure(objects, bbox, "tombstone 影响整层")
    } else if let Some(layer_id) = atom.layer_id() {
        let dirty = dirty_for_layer(state, Some(layer_id), "图层 tombstone".to_owned());
        if let Some(previous) = previous {
            let objects: BTreeSet<ObjectId> = previous
                .objects
                .values()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.id.clone())
                .collect();
            let bbox = previous
                .objects
                .values()
                .filter(|object| object.layer_id == layer_id)
                .filter_map(object_bbox)
                .reduce(|a, b| a.union(&b));
            dirty.union(DirtySet::structure(
                objects,
                bbox,
                "图层 tombstone（变更前）",
            ))
        } else {
            dirty
        }
    } else {
        DirtySet::none()
    }
}

fn dirty_for_property(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    atom: &Atom,
) -> DirtySet {
    let key = atom
        .payload
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if (atom.object_id().is_none() && matches!(key, "name" | "locked"))
        || (atom.object_id().is_some() && key == "locked")
    {
        return DirtySet::none();
    }
    let structural = STRUCTURE_PROPERTIES.contains(&key);
    if !structural {
        return if atom.object_id().is_some() {
            dirty_for_object(state, previous, atom, "属性修改")
        } else {
            dirty_for_layer(state, atom.layer_id(), format!("属性修改 {key}"))
        };
    }
    if key == "layer_id" && atom.object_id().is_some() {
        return DirtySet::whole_document(state, "图层归属变更 layer_id");
    }
    match atom.object_id() {
        Some(object_id) => {
            let seeds: BTreeSet<ObjectId> = std::iter::once(object_id.to_owned()).collect();
            let closure = structure_closure(state, &seeds);
            let mut bbox: Option<Bbox> = None;
            for id in &closure {
                let from_state = state.objects.get(id).and_then(object_bbox);
                let from_previous = previous
                    .and_then(|p| p.objects.get(id))
                    .and_then(object_bbox);
                if let Some(candidate) = from_state.or(from_previous) {
                    bbox = Some(match bbox {
                        Some(current) => current.union(&candidate),
                        None => candidate,
                    });
                }
            }
            if bbox.is_none() {
                return DirtySet::whole_document(state, format!("结构属性 {key} 无几何线索"));
            }
            DirtySet::structure(closure, bbox, format!("结构属性 {key}"))
        }
        None => {
            let layer_id = atom.layer_id();
            let mut dirty = dirty_for_layer(state, layer_id, format!("结构属性 {key}"));
            if key == "parent_id" || key == "layer_id" {
                dirty = DirtySet::whole_document(state, format!("图层归属变更 {key}"));
            }
            dirty
        }
    }
}

/// 依赖图传播闭包（设计文档 6.6）：从种子对象出发，收集所有可能受其影响的对象。
pub fn structure_closure(state: &DocumentState, seeds: &BTreeSet<ObjectId>) -> BTreeSet<ObjectId> {
    use std::collections::{HashMap, HashSet};

    let mut closure = seeds.clone();
    let mut queue: VecDeque<ObjectId> = seeds.iter().cloned().collect();
    if queue.is_empty() {
        return closure;
    }

    // 单次 O(N + L) 预构建借用邻接索引，避免 BFS 中 O(K*N) 全表重扫与重复字符串分配。
    let mut by_layer: HashMap<&str, Vec<&yanshi_core::Object>> =
        HashMap::with_capacity(state.layers.len());
    let mut instances_by_master: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut groups_by_member: HashMap<&str, Vec<&str>> = HashMap::new();
    for object in state.objects.values() {
        if object.is_deleted() {
            continue;
        }
        by_layer
            .entry(object.layer_id.as_str())
            .or_default()
            .push(object);
        if let Some(master) = object
            .data
            .get("master_ref")
            .and_then(|value| value.get("object_id"))
            .and_then(Value::as_str)
        {
            instances_by_master
                .entry(master)
                .or_default()
                .push(object.id.as_str());
        }
        if let Some(members) = object.data.get("members").and_then(Value::as_array) {
            for member in members {
                if let Some(member_id) = member
                    .get("object_id")
                    .and_then(Value::as_str)
                    .or_else(|| member.as_str())
                {
                    groups_by_member
                        .entry(member_id)
                        .or_default()
                        .push(object.id.as_str());
                }
            }
        }
    }

    let mut mask_hosts_by_obj: HashMap<&str, Vec<&str>> = HashMap::new();
    for layer in state.layers.values() {
        if layer.deleted_by.is_some() {
            continue;
        }
        let Some(mask_id) = layer.mask_id.as_deref() else {
            continue;
        };
        let Some(mask) = state.masks.get(mask_id) else {
            continue;
        };
        if mask.is_deleted() {
            continue;
        }
        if let Some(ref_obj) = mask_referenced_object(&mask.shape) {
            mask_hosts_by_obj
                .entry(ref_obj)
                .or_default()
                .push(layer.id.as_str());
        }
    }

    let mut min_expanded_z: HashMap<&str, i64> = HashMap::new();
    let mut expanded_host_layers: HashSet<&str> = HashSet::new();

    #[inline]
    fn enqueue(
        state: &DocumentState,
        closure: &mut BTreeSet<ObjectId>,
        queue: &mut VecDeque<ObjectId>,
        id: &str,
    ) {
        if !closure.contains(id) && state.objects.contains_key(id) {
            let owned = id.to_owned();
            closure.insert(owned.clone());
            queue.push_back(owned);
        }
    }

    while let Some(current) = queue.pop_front() {
        let Some(object) = state.objects.get(&current) else {
            continue;
        };

        let layer_key = object.layer_id.as_str();
        let prev_min_z = min_expanded_z.get(layer_key).copied();
        if prev_min_z.is_none_or(|prev| object.z_index < prev) {
            min_expanded_z.insert(layer_key, object.z_index);
            if let Some(siblings) = by_layer.get(layer_key) {
                for sibling in siblings {
                    if sibling.z_index >= object.z_index
                        && prev_min_z.is_none_or(|prev| sibling.z_index < prev)
                    {
                        enqueue(state, &mut closure, &mut queue, sibling.id.as_str());
                    }
                }
            }
        }
        if let Some(instances) = instances_by_master.get(current.as_str()) {
            for &instance in instances {
                enqueue(state, &mut closure, &mut queue, instance);
            }
        }
        if let Some(groups) = groups_by_member.get(current.as_str()) {
            for &group in groups {
                enqueue(state, &mut closure, &mut queue, group);
            }
        }
        if let Some(master) = object
            .data
            .get("master_ref")
            .and_then(|value| value.get("object_id"))
            .and_then(Value::as_str)
        {
            enqueue(state, &mut closure, &mut queue, master);
        }
        if let Some(hosts) = mask_hosts_by_obj.get(current.as_str()) {
            for &host in hosts {
                if expanded_host_layers.insert(host) {
                    if let Some(hosted_objs) = by_layer.get(host) {
                        for hosted in hosted_objs {
                            enqueue(state, &mut closure, &mut queue, hosted.id.as_str());
                        }
                    }
                }
            }
        }
    }
    closure
}

/// 把 dirty 集合转换为需要失效的 tile（设计文档 6.6）。
pub fn invalidated_tiles(grid: &TileGrid, state: &DocumentState, dirty: &DirtySet) -> Vec<TileKey> {
    match dirty.kind {
        DirtyKind::None => Vec::new(),
        DirtyKind::Full => grid.all_keys(),
        _ => {
            let bbox =
                dirty
                    .bbox
                    .unwrap_or(Bbox::new(0.0, 0.0, state.width as f64, state.height as f64));
            grid.keys_for_bbox(&bbox)
        }
    }
}

#[cfg(test)]
mod tests {
    /// 选区是"结构性"的：建立与删除都必须**整文档失效** ✓。
    #[test]
    fn selection_atoms_invalidate_the_whole_document() {
        let mut state = DocumentState::empty();
        state.doc_id = Some("doc_1".to_owned());
        state.width = 64;
        state.height = 64;
        let atom = |kind: AtomKind, id: &str, payload: serde_json::Value| {
            yanshi_core::Atom::new(kind, "human:1", "session:test", payload).with_id(id)
        };

        let create = atom(
            AtomKind::CreateSelection,
            "a_sel",
            json!({"selection_id": "sel_1",
                   "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 8, "h": 8}}}),
        );
        let plan = plan_dirty(&state, Some(&state), &create);
        assert!(
            !matches!(plan.kind, DirtyKind::None),
            "create_selection 必须触发失效（否则画面不更新），实际 {plan:?}"
        );

        let remove = atom(
            AtomKind::Tombstone,
            "a_del",
            json!({"selection_id": "sel_1"}),
        );
        let plan = plan_dirty(&state, Some(&state), &remove);
        assert!(
            !matches!(plan.kind, DirtyKind::None),
            "删除选区必须触发失效（否则画面停在裁剪后的版本），实际 {plan:?}"
        );
    }

    use super::*;
    use serde_json::json;
    use yanshi_core::{Layer, LayerType, Object, ObjectType, Transform};

    /// **精确位图区域**：当 atom 的像素**已经烘焙成位图**、且 payload 给了 `region` 时，
    #[test]
    fn an_exact_bitmap_import_only_invalidates_its_own_region() {
        let state = state_with_layers();
        let atom = |kind: AtomKind, id: &str, payload: serde_json::Value| {
            yanshi_core::Atom::new(kind, "human:1", "session:test", payload).with_id(id)
        };
        let empty_bytes =
            json!({"blob_hash": "sha256:00", "size": 4, "mime_type": "image/x-yanshi-raw"});

        let exact = atom(
            AtomKind::ImportImage,
            "a_img_exact",
            json!({"layer_id": "layer_1", "bitmap": empty_bytes,
                   "region": {"x": 40.0, "y": 30.0, "w": 16.0, "h": 8.0}}),
        );
        let plan = plan_dirty(&state, Some(&state), &exact);
        assert_eq!(
            plan.kind,
            DirtyKind::Geometry,
            "应只做几何失效，实际 {plan:?}"
        );
        let bbox = plan.bbox.expect("几何失效必须给 bbox");
        assert_eq!(
            (bbox.x, bbox.y, bbox.w, bbox.h),
            (40.0, 30.0, 16.0, 8.0),
            "失效范围应**只是** region 本身，实际 {plan:?}"
        );
        assert!(
            plan.objects.is_empty(),
            "精确区域不应把整层对象都标脏，实际 {plan:?}"
        );

        let conservative = atom(
            AtomKind::ImportImage,
            "a_img_loose",
            json!({"layer_id": "layer_1", "feather": 12.0,
                   "region": {"x": 40.0, "y": 30.0, "w": 16.0, "h": 8.0}}),
        );
        let plan = plan_dirty(&state, Some(&state), &conservative);
        assert_ne!(
            plan.kind,
            DirtyKind::Geometry,
            "带渲染侧加工的 atom 不能只失效 region，实际 {plan:?}"
        );
    }

    fn state_with_layers() -> DocumentState {
        let mut state = DocumentState::empty();
        state.width = 128;
        state.height = 128;
        for (index, id) in ["layer_1", "layer_2"].iter().enumerate() {
            state.layers.insert(
                (*id).to_owned(),
                Layer {
                    id: (*id).to_owned(),
                    name: (*id).to_owned(),
                    layer_type: LayerType::Raster,
                    parent_id: None,
                    z_index: index as i64,
                    blend_mode: "normal".to_owned(),
                    opacity: 1.0,
                    visible: true,
                    locked: false,
                    alpha_lock: false,
                    clipping_mask: false,
                    mask_id: None,
                    transform: Transform::IDENTITY,
                    medium: None,
                    style: None,
                    metadata: Value::Null,
                    blobs: Vec::new(),
                    created_by: "a1".to_owned(),
                    updated_by: None,
                    deleted_by: None,
                },
            );
        }
        state
    }

    fn shape(id: &str, layer: &str, z: i64, x: f64, y: f64, w: f64, h: f64) -> Object {
        Object {
            seq: 0,
            id: id.to_owned(),
            layer_id: layer.to_owned(),
            object_type: ObjectType::Shape,
            z_index: z,
            visible: true,
            enabled: true,
            locked: false,
            metadata: Value::Null,
            transform: Transform::IDENTITY,
            style: None,
            versions: vec!["a1".to_owned()],
            current_version: Some("a1".to_owned()),
            created_by: "a1".to_owned(),
            deleted_by: None,
            data: json!({"geometry": {"kind": "rect", "bbox": {"x": x, "y": y, "w": w, "h": h}}}),
            blobs: Vec::new(),
        }
    }

    fn stroke_atom(kind: AtomKind, payload: Value) -> Atom {
        Atom::new(kind, "human:1", "s", payload).with_id("atom_x")
    }

    #[test]
    fn geometry_change_invalidates_only_object_bbox() {
        let mut state = state_with_layers();
        state.objects.insert(
            "obj_a".to_owned(),
            shape("obj_a", "layer_1", 0, 10.0, 10.0, 20.0, 20.0),
        );
        state.objects.insert(
            "obj_b".to_owned(),
            shape("obj_b", "layer_1", 1, 100.0, 100.0, 10.0, 10.0),
        );
        let atom = stroke_atom(
            AtomKind::DrawStroke,
            json!({"object_id": "obj_a", "layer_id": "layer_1", "data": {"points": [[10.0, 10.0]]}}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        assert_eq!(dirty.kind, DirtyKind::Geometry);
        assert!(dirty.objects.is_empty());
        assert_eq!(dirty.bbox, Some(Bbox::new(10.0, 10.0, 20.0, 20.0)));

        let grid = TileGrid::new(32, 128, 128).unwrap();
        let tiles = invalidated_tiles(&grid, &state, &dirty);
        assert_eq!(tiles, vec![TileKey::new(0, 0)]);
    }

    #[test]
    fn property_change_propagates_through_structure_closure() {
        let mut state = state_with_layers();
        state.objects.insert(
            "obj_a".to_owned(),
            shape("obj_a", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
        );
        state.objects.insert(
            "obj_b".to_owned(),
            shape("obj_b", "layer_1", 2, 40.0, 40.0, 10.0, 10.0),
        );
        let atom = stroke_atom(
            AtomKind::SetProperty,
            json!({"object_id": "obj_a", "key": "z_index", "value": 5}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        assert_eq!(dirty.kind, DirtyKind::Structure);
        assert!(dirty.objects.contains("obj_a"));
        assert!(dirty.objects.contains("obj_b"));
        let bbox = dirty.bbox.unwrap();
        assert_eq!(bbox, Bbox::new(0.0, 0.0, 50.0, 50.0));
    }

    #[test]
    fn instance_and_group_references_enter_closure() {
        let mut state = state_with_layers();
        state.objects.insert(
            "master".to_owned(),
            shape("master", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
        );
        let mut instance = shape("inst", "layer_2", 0, 0.0, 0.0, 10.0, 10.0);
        instance.object_type = ObjectType::Instance;
        instance.data = json!({"master_ref": {"object_id": "master", "layer_id": "layer_1"}});
        state.objects.insert("inst".to_owned(), instance);
        let mut group = shape("group", "layer_2", 1, 0.0, 0.0, 10.0, 10.0);
        group.object_type = ObjectType::Group;
        group.data = json!({"members": [{"object_id": "master"}]});
        state.objects.insert("group".to_owned(), group);

        let seeds: BTreeSet<ObjectId> = std::iter::once("master".to_owned()).collect();
        let closure = structure_closure(&state, &seeds);
        assert!(closure.contains("master"));
        assert!(closure.contains("inst"), "实例依赖 master");
        assert!(closure.contains("group"), "组成员依赖 master");
    }

    #[test]
    fn declare_head_and_history_atoms_invalidate_everything() {
        let state = state_with_layers();
        let grid = TileGrid::new(32, 128, 128).unwrap();
        for kind in [AtomKind::DeclareHead, AtomKind::Revert, AtomKind::Reapply] {
            let atom = stroke_atom(
                kind,
                json!({"base": {"type": "atom", "id": "a1"}, "target": "a1"}),
            );
            let dirty = plan_dirty(&state, None, &atom);
            assert!(dirty.is_full(), "{kind} 应全量失效");
            assert_eq!(
                invalidated_tiles(&grid, &state, &dirty).len(),
                grid.tile_count()
            );
        }
    }

    #[test]
    fn tombstone_escalates_to_full_layer_structure() {
        let mut state = state_with_layers();
        let mut previous = state.clone();
        previous.objects.insert(
            "obj_a".to_owned(),
            shape("obj_a", "layer_1", 0, 5.0, 5.0, 10.0, 10.0),
        );
        let mut deleted = shape("obj_a", "layer_1", 0, 5.0, 5.0, 10.0, 10.0);
        deleted.deleted_by = Some("atom_x".to_owned());
        state.objects.insert("obj_a".to_owned(), deleted);

        let atom = stroke_atom(AtomKind::Tombstone, json!({"object_id": "obj_a"}));
        let dirty = plan_dirty(&state, Some(&previous), &atom);
        assert_eq!(dirty.kind, DirtyKind::Structure);
        assert!(dirty.bbox.is_some());
    }

    #[test]
    fn collab_and_annotation_atoms_are_no_ops() {
        let state = state_with_layers();
        for kind in [
            AtomKind::Comment,
            AtomKind::Suggest,
            AtomKind::Tag,
            AtomKind::CreateMask,
        ] {
            let atom = stroke_atom(kind, json!({"target_atom": "a1"}));
            assert!(plan_dirty(&state, None, &atom).is_none(), "{kind} 不应失效");
        }
    }

    #[test]
    fn layer_membership_change_invalidates_whole_document() {
        let mut state = state_with_layers();
        state.objects.insert(
            "obj_a".to_owned(),
            shape("obj_a", "layer_1", 0, 0.0, 0.0, 4.0, 4.0),
        );
        let atom = stroke_atom(
            AtomKind::SetProperty,
            json!({"object_id": "obj_a", "key": "layer_id", "value": "layer_2"}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        assert_eq!(dirty.kind, DirtyKind::Full, "图层归属变更保守全量失效");
        let bbox = dirty.bbox.unwrap();
        assert_eq!((bbox.w, bbox.h), (128.0, 128.0));
    }

    #[test]
    fn dirty_union_takes_most_conservative() {
        let geometry = DirtySet::geometry(Bbox::new(0.0, 0.0, 10.0, 10.0), "g");
        let full = DirtySet::full("f");
        assert!(geometry.clone().union(full).is_full());
        let other = DirtySet::geometry(Bbox::new(5.0, 5.0, 10.0, 10.0), "g2");
        let merged = geometry.union(other);
        assert_eq!(merged.bbox, Some(Bbox::new(0.0, 0.0, 15.0, 15.0)));
        assert!(DirtySet::none().union(DirtySet::none()).is_none());
    }

    fn path_shape(id: &str, layer: &str, z: i64, x: f64, y: f64, w: f64, h: f64) -> Object {
        let mut object = shape(id, layer, z, x, y, w, h);
        object.data = json!({"geometry": {"kind": "path",
            "subpaths": [{"start": [x, y], "closed": true, "segments": [
                {"op": "L", "to": [x + w, y]},
                {"op": "L", "to": [x + w, y + h]},
                {"op": "L", "to": [x, y + h]}]}]},
            "color": "#336655"});
        object
    }

    fn path_mask(id: &str, referenced: &str) -> yanshi_core::Selection {
        yanshi_core::Selection {
            id: id.to_owned(),
            shape: json!({"kind": "path", "object_id": referenced}),
            feather: 0.0,
            mode: "new".to_owned(),
            invert: false,
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: Vec::new(),
            created_by: "a1".to_owned(),
            deleted_by: None,
        }
    }

    /// 场景：`layer_1` 上有 path 对象 `path_src`（(0,0) 起 10×10）；
    fn state_with_path_mask() -> DocumentState {
        let mut state = state_with_layers();
        state.objects.insert(
            "path_src".to_owned(),
            path_shape("path_src", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
        );
        state.objects.insert(
            "host_obj".to_owned(),
            shape("host_obj", "layer_2", 0, 90.0, 90.0, 20.0, 20.0),
        );
        state
            .masks
            .insert("mask_1".to_owned(), path_mask("mask_1", "path_src"));
        state.layers.get_mut("layer_2").unwrap().mask_id = Some("mask_1".to_owned());
        state
    }

    fn covers(outer: &Bbox, inner: &Bbox) -> bool {
        outer.x <= inner.x
            && outer.y <= inner.y
            && outer.x + outer.w >= inner.x + inner.w
            && outer.y + outer.h >= inner.y + inner.h
    }

    /// **mask 反向查找**：只有「存活蒙版 × 存活图层 × path 引用」三者齐备
    #[test]
    fn mask_host_layers_reverse_lookup() {
        let state = state_with_path_mask();
        assert_eq!(
            mask_host_layers_of(&state, "path_src"),
            vec!["layer_2".to_owned()]
        );
        assert!(mask_host_layers_of(&state, "host_obj").is_empty());
        let mut dead_mask = state.clone();
        dead_mask.masks.get_mut("mask_1").unwrap().deleted_by = Some("a9".to_owned());
        assert!(mask_host_layers_of(&dead_mask, "path_src").is_empty());
        let mut rect_mask = state.clone();
        rect_mask.masks.get_mut("mask_1").unwrap().shape =
            json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 5, "h": 5}});
        assert!(mask_host_layers_of(&rect_mask, "path_src").is_empty());
    }

    /// **改被引用 path ⇒ 宿主图层标脏** ✓（二期遗留限制的正题）。
    #[test]
    fn moving_a_mask_referenced_path_dirties_the_host_layer() {
        let previous = state_with_path_mask();
        let mut state = previous.clone();
        state.objects.insert(
            "path_src".to_owned(),
            path_shape("path_src", "layer_1", 0, 20.0, 20.0, 10.0, 10.0),
        );
        let atom = stroke_atom(AtomKind::Move, json!({"object_id": "path_src"}));
        let dirty = plan_dirty(&state, Some(&previous), &atom);
        assert_eq!(dirty.kind, DirtyKind::Geometry);
        let bbox = dirty.bbox.expect("几何失效必须给 bbox");
        assert!(
            covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
            "宿主图层区域必须被标脏，实际 {bbox:?}"
        );
        let grid = TileGrid::new(32, 128, 128).unwrap();
        let tiles = invalidated_tiles(&grid, &state, &dirty);
        assert!(
            tiles.contains(&TileKey::new(2, 2)),
            "宿主对象所在 tile (2,2) 必须失效，实际 {tiles:?}"
        );
        let dirty_no_previous = plan_dirty(&state, None, &atom);
        let bbox = dirty_no_previous.bbox.expect("几何失效必须给 bbox");
        assert!(
            covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
            "无 previous 时宿主图层区域也必须被标脏，实际 {bbox:?}"
        );
    }

    /// **对象已不在现态（删除走的不是 tombstone 原子）时**，`dirty_for_object`
    #[test]
    fn moving_a_deleted_mask_referenced_path_dirties_the_host_layer() {
        let previous = state_with_path_mask();
        let mut state = previous.clone();
        state.objects.remove("path_src");
        let atom = stroke_atom(AtomKind::Move, json!({"object_id": "path_src"}));
        let dirty = plan_dirty(&state, Some(&previous), &atom);
        assert_eq!(dirty.kind, DirtyKind::Geometry);
        let bbox = dirty.bbox.expect("几何失效必须给 bbox");
        assert!(
            covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
            "已删除分支也必须标脏宿主图层，实际 {bbox:?}"
        );
    }

    /// **删被引用对象 ⇒ 宿主图层进结构 dirty** ✓：蒙版随之失效（渲染侧
    #[test]
    fn tombstoning_a_mask_referenced_path_dirties_the_host_layer() {
        let previous = state_with_path_mask();
        let mut state = previous.clone();
        state.objects.get_mut("path_src").unwrap().deleted_by = Some("atom_x".to_owned());
        let atom = stroke_atom(AtomKind::Tombstone, json!({"object_id": "path_src"}));
        let dirty = plan_dirty(&state, Some(&previous), &atom);
        assert_eq!(dirty.kind, DirtyKind::Structure);
        assert!(
            dirty.objects.contains("host_obj"),
            "宿主图层对象必须进 dirty 集，实际 {:?}",
            dirty.objects
        );
        let bbox = dirty.bbox.expect("结构失效必须给 bbox");
        assert!(
            covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
            "宿主图层区域必须被标脏，实际 {bbox:?}"
        );
    }

    /// **结构属性改到被引用对象 ⇒ 闭包要走到宿主图层** ✓（`visible` 等
    #[test]
    fn structural_property_on_a_mask_referenced_path_reaches_the_host_layer() {
        let state = state_with_path_mask();
        let atom = stroke_atom(
            AtomKind::SetProperty,
            json!({"object_id": "path_src", "key": "visible", "value": false}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        assert_eq!(dirty.kind, DirtyKind::Structure);
        assert!(
            dirty.objects.contains("host_obj"),
            "闭包必须含宿主图层对象，实际 {:?}",
            dirty.objects
        );
        let bbox = dirty.bbox.expect("结构失效必须给 bbox");
        assert!(
            covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
            "宿主图层区域必须被标脏，实际 {bbox:?}"
        );
    }

    /// **回归**：没有蒙版引用时，脏区与本包改动前**逐项一致**——
    #[test]
    fn unreferenced_path_move_dirties_only_its_own_union() {
        let mut previous = state_with_layers();
        previous.objects.insert(
            "path_src".to_owned(),
            path_shape("path_src", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
        );
        previous.objects.insert(
            "host_obj".to_owned(),
            shape("host_obj", "layer_2", 0, 90.0, 90.0, 20.0, 20.0),
        );
        let mut state = previous.clone();
        state.objects.insert(
            "path_src".to_owned(),
            path_shape("path_src", "layer_1", 0, 20.0, 20.0, 10.0, 10.0),
        );
        let atom = stroke_atom(AtomKind::Move, json!({"object_id": "path_src"}));
        let dirty = plan_dirty(&state, Some(&previous), &atom);
        assert_eq!(dirty.kind, DirtyKind::Geometry);
        assert!(dirty.objects.is_empty());
        assert_eq!(dirty.bbox, Some(Bbox::new(0.0, 0.0, 30.0, 30.0)));
    }

    /// `revert` 链是**迭代**解包的 ✓（2026-10-28，审计 Batch 2）：3 层嵌套不递归 ✓，
    #[test]
    fn a_nested_revert_chain_resolves_iteratively() {
        let mut log = AtomLog::new();
        log.append(
            yanshi_core::Atom::new(
                AtomKind::Comment,
                "human:1",
                "session:t",
                json!({"target_atom": "a_missing", "text": "t"}),
            )
            .with_id("a_comment"),
        )
        .unwrap();
        let mut prev = "a_comment".to_owned();
        for i in 0..3 {
            let id = format!("a_r{i}");
            log.append(
                yanshi_core::Atom::new(
                    AtomKind::Revert,
                    "human:1",
                    "session:t",
                    json!({"target": prev}),
                )
                .with_id(&id),
            )
            .unwrap();
            prev = id;
        }
        let state = state_with_layers();
        let plan = plan_dirty_with_log(&state, Some(&state), &log, log.get(&prev).unwrap());
        assert_eq!(plan.kind, DirtyKind::Full, "撤销 Comment 无几何线索 ⇒ 全量");
        assert!(
            plan.reason.contains("撤销目标本身全量失效"),
            "3 层链在第 2 层就被再放大一次，实际 {}",
            plan.reason
        );

        let one = plan_dirty_with_log(&state, Some(&state), &log, log.get("a_r0").unwrap());
        assert!(
            one.reason.contains("无几何线索"),
            "1 层应保留旧文案，实际 {}",
            one.reason
        );
    }

    /// **超深／成环的 revert 链不许死循环或爆栈** ✓（2026-10-28，审计 Batch 2）：
    #[test]
    fn a_revert_chain_deeper_than_the_cap_falls_back_to_full() {
        let mut log = AtomLog::new();
        log.append(
            yanshi_core::Atom::new(
                AtomKind::Comment,
                "human:1",
                "session:t",
                json!({"target_atom": "a_missing", "text": "t"}),
            )
            .with_id("a_comment"),
        )
        .unwrap();
        let mut prev = "a_comment".to_owned();
        for i in 0..100 {
            let id = format!("a_deep{i}");
            log.append(
                yanshi_core::Atom::new(
                    AtomKind::Revert,
                    "human:1",
                    "session:t",
                    json!({"target": prev}),
                )
                .with_id(&id),
            )
            .unwrap();
            prev = id;
        }
        let state = state_with_layers();
        let plan = plan_dirty_with_log(&state, Some(&state), &log, log.get(&prev).unwrap());
        assert_eq!(plan.kind, DirtyKind::Full);
        assert!(
            plan.reason.contains("超过"),
            "超深链必须说清是上限触发的，实际 {}",
            plan.reason
        );
    }

    #[test]
    fn plan_dirty_with_snapshot_matches_full_clone_across_mutations() {
        let mut log = AtomLog::new();
        let mut state = DocumentState::empty();
        let apply_and_check = |state: &mut DocumentState, log: &mut AtomLog, atom: Atom| {
            let snap = PreviousDirtySnapshot::capture(state, log, &atom);
            let cloned_prev = state.clone();
            let seq = log.append(atom).unwrap().seq();
            let stored = log.by_seq(seq).unwrap().clone();
            *state =
                yanshi_core::state_at(log, seq, &mut yanshi_core::StateAtCache::with_capacity(4))
                    .unwrap()
                    .state;
            let expected = plan_dirty_with_log(state, Some(&cloned_prev), log, &stored);
            let actual = plan_dirty_with_snapshot(state, &snap, log, &stored);
            assert_eq!(actual, expected, "mismatch for {:?}", stored.kind);
            stored.id
        };

        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(
                AtomKind::CreateDocument,
                "u",
                "s",
                json!({"doc_id": "d", "width": 512, "height": 512}),
            ),
        );
        let s1 = apply_and_check(
            &mut state,
            &mut log,
            Atom::new(
                AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o1",
                    "layer_id": "layer_default",
                    "brush": {"size": 8.0},
                    "points": [{"x": 20.0, "y": 20.0}, {"x": 80.0, "y": 80.0}]
                }),
            ),
        );
        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(
                AtomKind::Move,
                "u",
                "s",
                json!({"object_id": "o1", "dx": 40.0, "dy": 10.0}),
            ),
        );
        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(
                AtomKind::SetProperty,
                "u",
                "s",
                json!({"object_id": "o1", "key": "opacity", "value": 0.5}),
            ),
        );
        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(
                AtomKind::SetProperty,
                "u",
                "s",
                json!({"object_id": "o1", "key": "visible", "value": false}),
            ),
        );
        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(AtomKind::Tombstone, "u", "s", json!({"object_id": "o1"})),
        );
        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(AtomKind::Revert, "u", "s", json!({"target": s1})),
        );
        apply_and_check(
            &mut state,
            &mut log,
            Atom::new(AtomKind::Reapply, "u", "s", json!({"target": s1})),
        );
    }
}
