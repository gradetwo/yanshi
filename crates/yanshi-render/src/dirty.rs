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

/// 前态只读寻址视图：统一 `Option<&DocumentState>` 与 `&PreviousDirtySnapshot` 的前态查询，
/// 消除 `plan_dirty_with_log` 与 `plan_dirty_with_snapshot` 之间的重复实现。
trait PreviousStateView {
    /// 对象几何/非结构属性修改前的前态信息：`(old_bbox_in, old_bbox_raw, old_dependents_bbox, old_mask_host_bbox)`。
    fn object_previous_info(
        &self,
        object_id: &str,
    ) -> (Option<Bbox>, Option<Bbox>, Option<Bbox>, Option<Bbox>);

    /// 对象 tombstone 前的前态信息：`(layer_id, bbox, mask_host_objects, mask_host_bbox)`。
    fn tombstone_object_previous(
        &self,
        object_id: &str,
    ) -> (Option<String>, Option<Bbox>, Vec<ObjectId>, Option<Bbox>);

    /// 图层 tombstone 前的前态脏区。
    fn tombstone_layer_previous(&self, layer_id: &str) -> Option<DirtySet>;

    /// 结构属性变更前某闭包对象的旧包围盒。
    fn structure_object_bbox(&self, object_id: &str) -> Option<Bbox>;
}

impl PreviousStateView for Option<&DocumentState> {
    fn object_previous_info(
        &self,
        object_id: &str,
    ) -> (Option<Bbox>, Option<Bbox>, Option<Bbox>, Option<Bbox>) {
        let Some(prev) = *self else {
            return (None, None, None, None);
        };
        let obj = prev.objects.get(object_id);
        let old_bbox_in = obj.and_then(|o| object_bbox_in(prev, o));
        let old_bbox_raw = obj.and_then(object_bbox);
        let mut old_dependents_bbox: Option<Bbox> = None;
        for dependent in dependents_of(prev, object_id) {
            if let Some(b) = prev
                .objects
                .get(&dependent)
                .and_then(|o| object_bbox_in(prev, o))
            {
                old_dependents_bbox = Some(match old_dependents_bbox {
                    Some(cur) => union_bbox(cur, b),
                    None => b,
                });
            }
        }
        let old_mask_host_bbox = mask_host_bbox(prev, object_id);
        (
            old_bbox_in,
            old_bbox_raw,
            old_dependents_bbox,
            old_mask_host_bbox,
        )
    }

    fn tombstone_object_previous(
        &self,
        object_id: &str,
    ) -> (Option<String>, Option<Bbox>, Vec<ObjectId>, Option<Bbox>) {
        let Some(prev) = *self else {
            return (None, None, Vec::new(), None);
        };
        let obj = prev.objects.get(object_id);
        let layer_id = obj.map(|o| o.layer_id.clone());
        let bbox = obj.and_then(object_bbox);
        let mut host_objs = Vec::new();
        let mut host_bbox: Option<Bbox> = None;
        if !prev.masks.is_empty() {
            for host in mask_host_layers_of(prev, object_id) {
                for hosted in prev.objects_in_layer(&host) {
                    host_objs.push(hosted.id.clone());
                    if let Some(candidate) = object_bbox(hosted) {
                        host_bbox = Some(match host_bbox {
                            Some(cur) => cur.union(&candidate),
                            None => candidate,
                        });
                    }
                }
                if let Some(bounds) = layer_bbox(prev, &host) {
                    host_bbox = Some(match host_bbox {
                        Some(cur) => cur.union(&bounds),
                        None => bounds,
                    });
                }
            }
        }
        (layer_id, bbox, host_objs, host_bbox)
    }

    fn tombstone_layer_previous(&self, layer_id: &str) -> Option<DirtySet> {
        let prev = (*self)?;
        let objects: BTreeSet<ObjectId> = prev
            .objects
            .values()
            .filter(|object| object.layer_id == layer_id)
            .map(|object| object.id.clone())
            .collect();
        let bbox = prev
            .objects
            .values()
            .filter(|object| object.layer_id == layer_id)
            .filter_map(object_bbox)
            .reduce(|a, b| a.union(&b));
        Some(DirtySet::structure(
            objects,
            bbox,
            "图层 tombstone（变更前）",
        ))
    }

    fn structure_object_bbox(&self, object_id: &str) -> Option<Bbox> {
        (*self)
            .and_then(|prev| prev.objects.get(object_id))
            .and_then(object_bbox)
    }
}

impl PreviousStateView for &PreviousDirtySnapshot {
    fn object_previous_info(
        &self,
        object_id: &str,
    ) -> (Option<Bbox>, Option<Bbox>, Option<Bbox>, Option<Bbox>) {
        match *self {
            PreviousDirtySnapshot::Object {
                object_id: snap_id,
                old_bbox_in,
                old_bbox_raw,
                old_dependents_bbox,
                old_mask_host_bbox,
            } if snap_id == object_id => (
                *old_bbox_in,
                *old_bbox_raw,
                *old_dependents_bbox,
                *old_mask_host_bbox,
            ),
            _ => (None, None, None, None),
        }
    }

    fn tombstone_object_previous(
        &self,
        object_id: &str,
    ) -> (Option<String>, Option<Bbox>, Vec<ObjectId>, Option<Bbox>) {
        match *self {
            PreviousDirtySnapshot::ObjectTombstone {
                object_id: snap_id,
                layer_id,
                bbox,
                mask_host_objects,
                mask_host_bbox,
            } if snap_id == object_id => (
                layer_id.clone(),
                *bbox,
                mask_host_objects.iter().cloned().collect(),
                *mask_host_bbox,
            ),
            _ => (None, None, Vec::new(), None),
        }
    }

    fn tombstone_layer_previous(&self, layer_id: &str) -> Option<DirtySet> {
        match *self {
            PreviousDirtySnapshot::LayerTombstone {
                layer_id: snap_lid,
                objects,
                bbox,
            } if snap_lid == layer_id => Some(DirtySet::structure(
                objects.clone(),
                *bbox,
                "图层 tombstone（变更前）",
            )),
            _ => None,
        }
    }

    fn structure_object_bbox(&self, object_id: &str) -> Option<Bbox> {
        match *self {
            PreviousDirtySnapshot::StructureProperty { bboxes } => bboxes.get(object_id).copied(),
            _ => None,
        }
    }
}

/// 依据原子规划失效范围（设计文档 6.6）。
pub fn plan_dirty(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    atom: &Atom,
) -> DirtySet {
    plan_dirty_core(state, &previous, atom)
}

/// 结合日志规划失效范围：`revert` / `reapply` 会尽量归约到目标原子的 dirty。
pub fn plan_dirty_with_log(
    state: &DocumentState,
    previous: Option<&DocumentState>,
    log: &AtomLog,
    atom: &Atom,
) -> DirtySet {
    plan_dirty_with_log_core(state, &previous, log, atom)
}

fn plan_dirty_with_log_core<P: PreviousStateView>(
    state: &DocumentState,
    previous: &P,
    log: &AtomLog,
    atom: &Atom,
) -> DirtySet {
    if !matches!(atom.kind, AtomKind::Revert | AtomKind::Reapply) {
        return plan_dirty_core(state, previous, atom);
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
                plan_dirty_core(state, previous, target),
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

fn plan_dirty_core<P: PreviousStateView>(
    state: &DocumentState,
    previous: &P,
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
        AtomKind::UpdateMask => {
            if let Some(patch) = atom.payload.get("patch") {
                let is_replace = patch.get("op").and_then(Value::as_str) == Some("replace_all");
                if !is_replace {
                    if let Some(arr) = patch.get("bbox").and_then(Value::as_array) {
                        if arr.len() == 4 {
                            if let (Some(x), Some(y), Some(w), Some(h)) = (
                                arr[0].as_f64(),
                                arr[1].as_f64(),
                                arr[2].as_f64(),
                                arr[3].as_f64(),
                            ) {
                                if w > 0.0 && h > 0.0 {
                                    return DirtySet::geometry(
                                        Bbox::new(x, y, w, h),
                                        "update_mask 局部蒙版涂抹",
                                    );
                                }
                            }
                        }
                    }
                }
            }
            DirtySet::whole_document(state, "update_mask 更新蒙版")
        }
        AtomKind::DeleteMask => DirtySet::whole_document(state, "delete_mask 删除蒙版"),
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
                _ => dirty_for_object_core(state, previous, atom, "创建对象"),
            }
        }
        AtomKind::Tombstone => dirty_for_tombstone_core(state, previous, atom),
        AtomKind::SetProperty => dirty_for_property_core(state, previous, atom),
        AtomKind::Move | AtomKind::Transform | AtomKind::Supersede => {
            dirty_for_object_core(state, previous, atom, "结构/几何修改")
        }
        AtomKind::BakeLayer => {
            DirtySet::whole_document(state, "bake_layer 替换整层图元（基底 Blob 换新）")
        }
        AtomKind::BakeDocument => {
            DirtySet::whole_document(state, "bake_document 逐层替换图元（各层基底 Blob 换新）")
        }
        AtomKind::SetBackground => DirtySet::whole_document(state, "set_background 改变文档底色"),
        AtomKind::DipInk | AtomKind::ApplyAlum => DirtySet::none(),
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
                dirty_for_object_core(state, previous, atom, "几何修改")
            } else if let Some(region) = exact_bitmap_region(&atom.payload) {
                DirtySet::geometry(region, format!("{kind} 精确区域"))
            } else {
                dirty_for_layer(state, atom.layer_id(), format!("{kind} 影响整层"))
            }
        }
        _ => DirtySet::none(),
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
    plan_dirty_with_log_core(state, &previous, log, atom)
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

fn dirty_for_object_core<P: PreviousStateView>(
    state: &DocumentState,
    previous: &P,
    atom: &Atom,
    reason: impl Into<String>,
) -> DirtySet {
    let reason = reason.into();
    let Some(object_id) = atom.object_id() else {
        return dirty_for_layer(state, atom.layer_id(), reason);
    };
    let (old_bbox_in, old_bbox_raw, old_dependents_bbox, old_mask_host_bbox) =
        previous.object_previous_info(object_id);
    if let Some(object) = state.objects.get(object_id) {
        if let Some(bbox) = object_bbox_in(state, object) {
            if bbox.w > 0.0 && bbox.h > 0.0 {
                let mut union = old_bbox_in.map(|old| union_bbox(old, bbox)).unwrap_or(bbox);
                for dependent in dependents_of(state, object_id) {
                    if let Some(b) = state
                        .objects
                        .get(&dependent)
                        .and_then(|o| object_bbox_in(state, o))
                    {
                        union = union_bbox(union, b);
                    }
                }
                if let Some(dep_b) = old_dependents_bbox {
                    union = union_bbox(union, dep_b);
                }
                if let Some(host_bbox) = mask_host_bbox(state, object_id) {
                    union = union_bbox(union, host_bbox);
                }
                if let Some(host_bbox) = old_mask_host_bbox {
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
    if let Some(bbox) = old_bbox_in.or(old_bbox_raw) {
        let mut union = bbox;
        if let Some(host_bbox) = mask_host_bbox(state, object_id) {
            union = union_bbox(union, host_bbox);
        }
        if let Some(host_bbox) = old_mask_host_bbox {
            union = union_bbox(union, host_bbox);
        }
        return DirtySet::geometry(union, format!("{reason}: {object_id} 已删除"));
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

fn dirty_for_tombstone_core<P: PreviousStateView>(
    state: &DocumentState,
    previous: &P,
    atom: &Atom,
) -> DirtySet {
    if let Some(object_id) = atom.object_id() {
        let (prev_lid, prev_bbox, prev_host_objs, prev_host_bbox) =
            previous.tombstone_object_previous(object_id);
        let layer_id = prev_lid.or_else(|| {
            state
                .objects
                .get(object_id)
                .map(|object| object.layer_id.clone())
        });
        let mut objects: BTreeSet<ObjectId> = std::iter::once(object_id.to_owned()).collect();
        let mut bbox: Option<Bbox> =
            prev_bbox.or_else(|| state.objects.get(object_id).and_then(object_bbox));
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
        objects.extend(prev_host_objs);
        if let Some(bounds) = prev_host_bbox {
            bbox = Some(match bbox {
                Some(current) => current.union(&bounds),
                None => bounds,
            });
        }
        DirtySet::structure(objects, bbox, "tombstone 影响整层")
    } else if let Some(layer_id) = atom.layer_id() {
        let dirty = dirty_for_layer(state, Some(layer_id), "图层 tombstone".to_owned());
        if let Some(prev_dirty) = previous.tombstone_layer_previous(layer_id) {
            dirty.union(prev_dirty)
        } else {
            dirty
        }
    } else {
        DirtySet::none()
    }
}

fn dirty_for_property_core<P: PreviousStateView>(
    state: &DocumentState,
    previous: &P,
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
            dirty_for_object_core(state, previous, atom, "属性修改")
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
                let from_previous = previous.structure_object_bbox(id);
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
#[path = "dirty_tests.rs"]
mod tests;
