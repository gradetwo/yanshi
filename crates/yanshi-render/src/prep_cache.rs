//! **对象前置工作缓存**（#1 第一期，路线 A）：把渲染循环里每对象必做的

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use yanshi_core::{Bbox, DocumentState, Object, ObjectType};

use crate::object::{
    object_bbox_in, parse_object, resolve_instance, transform_primitive, Primitive,
};

/// 前置缓存容量上限（条目数；与 `fp_cache` 同例，超限整表清空）。
pub const PREP_CACHE_CAP: usize = 262144;

/// 解析链上的一环：对象身份＋版本＋变换（位表示，`-0.0` 与 `0.0` 区分、
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrepChainLink {
    /// 对象 id。
    pub id: String,
    /// `current_version`（`None` ⇒ 无版本对象，不缓存：与 `fp_cache` 同例，
    pub version: Option<String>,
    /// `transform.matrix` 的位表示。
    pub matrix: [u64; 6],
    /// `transform.pivot` 的位表示（旧指纹与旧 `fp_cache` 键都漏了它，
    pub pivot: [u64; 2],
    /// `data` 的结构哈希（无分配遍历，见 [`hash_data_value`]；64 位碰撞
    pub data_hash: u64,
    /// 对象类型标记（`data` 里没有类型，`parse_object` 按类型分派 ⇒
    pub object_type: u8,
}

/// 前置缓存的键。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PrepCacheKey {
    /// 普通对象：只跟自身。
    Plain(PrepChainLink),
    /// 快照实例（`sync_policy: none`）：解析不走链，只跟自身。
    InstanceSnapshot(PrepChainLink),
    /// 跟随实例：自身＋解析链（链上每一环都是 `master_ref` 指向的对象，
    InstanceChain {
        /// 实例自身。
        head: PrepChainLink,
        /// 解析链（不含自身）。
        chain: Vec<PrepChainLink>,
    },
}

/// 单条缓存条目：变换后图元＋包围盒（整层作用图元记 `None`）。
#[derive(Debug, Clone)]
pub struct PrepEntry {
    /// 变换后图元（循环 `match primitive` 直接消费，须为 owned 克隆）。
    pub primitive: Primitive,
    /// 包围盒（文档坐标；`None` ⇒ 整层作用图元，循环不做几何裁剪）。
    pub bbox: Option<Bbox>,
    /// 仅对激活外观的 `Stroke` 缓存解析结果（默认无外观为 `None`，零分配）。
    pub appearance: Option<crate::brush::StrokeAppearance>,
}

/// 前置缓存的可观测读数（判据据此断言"二次渲染命中"）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrepCacheStats {
    /// 命中次数。
    pub hits: u64,
    /// 未命中次数（键已建成但表里没有 ⇒ 现算一次再存入）。
    pub misses: u64,
    /// 当前条目数。
    pub entries: usize,
}

#[derive(Debug, Clone)]
struct EarlyBbox {
    version: String,
    matrix: [u64; 6],
    pivot: [u64; 2],
    object_type: u8,
    bbox: Option<Bbox>,
}

fn early_bbox_matches(entry: &EarlyBbox, object: &Object) -> bool {
    Some(entry.version.as_str()) == object.current_version.as_deref()
        && entry.matrix == object.transform.matrix.map(f64::to_bits)
        && entry.pivot == object.transform.pivot.map(f64::to_bits)
        && entry.object_type == object_type_tag(object.object_type)
}

#[derive(Debug, Clone)]
struct PlainPrepSlot {
    version: String,
    matrix: [u64; 6],
    pivot: [u64; 2],
    data_hash: u64,
    object_type: u8,
    entry: Arc<PrepEntry>,
}

/// 前置缓存本体（渲染器以 `Mutex` 持有，与 `below`/`above` 同例）。
#[derive(Debug, Default)]
pub struct PrepCache {
    map: HashMap<PrepCacheKey, Arc<PrepEntry>>,
    /// 非 Instance 普通对象按 id 直查（命中时零 `String` 克隆、零 `PrepCacheKey` 构造）。
    plain_by_id: HashMap<String, PlainPrepSlot>,
    /// 早裁包围盒（见 [`EarlyBbox`]）：键＝对象 id。
    bboxes: HashMap<String, EarlyBbox>,
    hits: u64,
    misses: u64,
}

/// Pre-parsed document snapshot holding shared `Arc<PrepEntry>` values for all active objects.
#[derive(Debug, Clone)]
pub struct PreparedDocument {
    entries: HashMap<String, Arc<PrepEntry>>,
}

impl PreparedDocument {
    /// Pre-parse every active (non-deleted, visible, enabled) object in `state`.
    pub fn from_state(state: &DocumentState) -> Self {
        let mut entries = HashMap::with_capacity(state.objects.len());
        for (id, object) in &state.objects {
            if object.deleted_by.is_some() || !object.visible || !object.enabled {
                continue;
            }
            entries.insert(id.clone(), Arc::new(compute_prep_entry(state, object)));
        }
        Self { entries }
    }

    /// Number of pre-parsed active objects.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no active objects were pre-parsed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up a pre-parsed object entry by object ID (zero deep clone).
    pub fn get(&self, object_id: &str) -> Option<&Arc<PrepEntry>> {
        self.entries.get(object_id)
    }
}

impl PrepCache {
    /// 空缓存。
    pub fn new() -> Self {
        Self::default()
    }

    /// 非 Instance 对象零分配查表（按 `&str` 索引并校验版本/变换/类型/数据哈希）。
    pub fn lookup_plain_arc(&mut self, object: &Object) -> Option<Arc<PrepEntry>> {
        let version = object.current_version.as_deref()?;
        if let Some(slot) = self.plain_by_id.get(object.id.as_str()) {
            if slot.version == version
                && slot.object_type == object_type_tag(object.object_type)
                && slot.matrix == object.transform.matrix.map(f64::to_bits)
                && slot.pivot == object.transform.pivot.map(f64::to_bits)
                && slot.data_hash == hash_data_value(&object.data)
            {
                self.hits += 1;
                return Some(Arc::clone(&slot.entry));
            }
        }
        self.misses += 1;
        None
    }

    /// 存入非 Instance 对象前置条目（超限清空）。
    pub fn insert_plain_arc(&mut self, object: &Object, entry: Arc<PrepEntry>) {
        let Some(version) = object.current_version.clone() else {
            return;
        };
        if self.plain_by_id.len() >= PREP_CACHE_CAP {
            self.plain_by_id.clear();
        }
        self.plain_by_id.insert(
            object.id.clone(),
            PlainPrepSlot {
                version,
                matrix: object.transform.matrix.map(f64::to_bits),
                pivot: object.transform.pivot.map(f64::to_bits),
                data_hash: hash_data_value(&object.data),
                object_type: object_type_tag(object.object_type),
                entry,
            },
        );
    }

    /// 查（零深拷贝 `Arc`）：命中 ⇒ 计数并返回共享引用；未命中 ⇒ 计数并返回 `None`。
    pub fn lookup_arc(&mut self, key: &PrepCacheKey) -> Option<Arc<PrepEntry>> {
        match self.map.get(key) {
            Some(entry) => {
                self.hits += 1;
                Some(Arc::clone(entry))
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// 查：命中 ⇒ 计数并返回克隆；未命中 ⇒ 计数并返回 `None`。
    pub fn lookup(&mut self, key: &PrepCacheKey) -> Option<PrepEntry> {
        self.lookup_arc(key).map(|arc| (*arc).clone())
    }

    /// 存（共享 `Arc`）：超限先整表清空再存。
    pub fn insert_arc(&mut self, key: PrepCacheKey, entry: Arc<PrepEntry>) {
        if self.map.len() >= PREP_CACHE_CAP {
            self.map.clear();
        }
        self.map.insert(key, entry);
    }

    /// 存：超限先整表清空再存（正确性不受影响，只多算一次；
    pub fn insert(&mut self, key: PrepCacheKey, entry: PrepEntry) {
        self.insert_arc(key, Arc::new(entry));
    }

    /// Pre-warm both `map` and `bboxes` for every active object in `state` in a single lock.
    pub fn warm_document(&mut self, state: &DocumentState) -> PreparedDocument {
        let mut entries = HashMap::with_capacity(state.objects.len());
        for (id, object) in &state.objects {
            if object.deleted_by.is_some() || !object.visible || !object.enabled {
                continue;
            }
            let arc = if let Some(key) = prep_key_for(state, object) {
                if let Some(existing) = self.map.get(&key) {
                    Arc::clone(existing)
                } else {
                    let computed = Arc::new(compute_prep_entry(state, object));
                    self.store_bbox(object, computed.bbox);
                    self.insert_arc(key, Arc::clone(&computed));
                    computed
                }
            } else {
                Arc::new(compute_prep_entry(state, object))
            };
            entries.insert(id.clone(), arc);
        }
        PreparedDocument { entries }
    }

    /// **早裁查表**：命中 ⇒ 返回**同一版本／变换下**算过的盒子
    pub fn lookup_bbox(&self, object: &Object) -> Option<Option<Bbox>> {
        let entry = self.bboxes.get(&object.id)?;
        if early_bbox_matches(entry, object) {
            Some(entry.bbox)
        } else {
            None
        }
    }

    /// **早裁存表**。无版本对象不存（与 [`prep_key_for`] 同例：没有版本就不能
    pub fn store_bbox(&mut self, object: &Object, bbox: Option<Bbox>) {
        let Some(version) = object.current_version.clone() else {
            return;
        };
        if self.bboxes.len() >= PREP_CACHE_CAP {
            self.bboxes.clear();
        }
        self.bboxes.insert(
            object.id.clone(),
            EarlyBbox {
                version,
                matrix: object.transform.matrix.map(f64::to_bits),
                pivot: object.transform.pivot.map(f64::to_bits),
                object_type: object_type_tag(object.object_type),
                bbox,
            },
        );
    }

    /// 读数。
    pub fn stats(&self) -> PrepCacheStats {
        PrepCacheStats {
            hits: self.hits,
            misses: self.misses,
            entries: self.map.len() + self.plain_by_id.len(),
        }
    }
}

/// 环境开关的缺省值：`YANSHI_PREP_CACHE=0` ⇒ 关，其余（含未设）⇒ 开。
pub fn prep_cache_enabled_from_env() -> bool {
    std::env::var_os("YANSHI_PREP_CACHE").is_none_or(|v| v != "0")
}

#[inline(always)]
fn fnv1a_byte(mut h: u64, b: u8) -> u64 {
    h ^= b as u64;
    h.wrapping_mul(0x1000_0000_01b3)
}

#[inline(always)]
fn fnv1a_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

#[inline(always)]
fn fnv1a_u64(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(0x1000_0000_01b3)
}

fn hash_data_value(value: &Value) -> u64 {
    fn walk(value: &Value, mut h: u64) -> u64 {
        match value {
            Value::Null => fnv1a_byte(h, 0),
            Value::Bool(b) => fnv1a_byte(fnv1a_byte(h, 1), u8::from(*b)),
            Value::Number(n) => {
                h = fnv1a_byte(h, 2);
                if let Some(u) = n.as_u64() {
                    fnv1a_u64(fnv1a_byte(h, 0), u)
                } else if let Some(i) = n.as_i64() {
                    fnv1a_u64(fnv1a_byte(h, 1), i as u64)
                } else if let Some(f) = n.as_f64() {
                    fnv1a_u64(fnv1a_byte(h, 2), f.to_bits())
                } else {
                    h
                }
            }
            Value::String(s) => {
                h = fnv1a_u64(fnv1a_byte(h, 3), s.len() as u64);
                fnv1a_bytes(h, s.as_bytes())
            }
            Value::Array(items) => {
                h = fnv1a_u64(fnv1a_byte(h, 4), items.len() as u64);
                for item in items {
                    h = walk(item, h);
                }
                h
            }
            Value::Object(map) => {
                h = fnv1a_u64(fnv1a_byte(h, 5), map.len() as u64);
                for (key, item) in map {
                    h = fnv1a_u64(h, key.len() as u64);
                    h = fnv1a_bytes(h, key.as_bytes());
                    h = walk(item, h);
                }
                h
            }
        }
    }
    walk(value, 0xcbf2_9ce4_8422_2325)
}

fn object_type_tag(object_type: ObjectType) -> u8 {
    match object_type {
        ObjectType::Stroke => 0,
        ObjectType::Shape => 1,
        ObjectType::Text => 2,
        ObjectType::Adjustment => 3,
        ObjectType::Filter => 4,
        ObjectType::RasterPatch => 5,
        ObjectType::Retouch => 6,
        ObjectType::Liquify => 7,
        ObjectType::Instance => 8,
        ObjectType::Group => 9,
        ObjectType::Path => 10,
    }
}

fn link_of(object: &Object) -> PrepChainLink {
    PrepChainLink {
        id: object.id.clone(),
        version: object.current_version.clone(),
        matrix: object.transform.matrix.map(f64::to_bits),
        pivot: object.transform.pivot.map(f64::to_bits),
        data_hash: hash_data_value(&object.data),
        object_type: object_type_tag(object.object_type),
    }
}

/// 为单个对象建前置缓存键（`None` ⇒ 不缓存，走原路径现算）。
pub fn prep_key_for(state: &DocumentState, object: &Object) -> Option<PrepCacheKey> {
    let _ = object.current_version.as_ref()?;
    let head = link_of(object);
    if object.object_type != ObjectType::Instance {
        return Some(PrepCacheKey::Plain(head));
    }
    if object.data.get("sync_policy").and_then(Value::as_str) == Some("none") {
        if object.data.get("snapshot").is_some() {
            return Some(PrepCacheKey::InstanceSnapshot(head));
        }
        return None;
    }
    let mut chain = Vec::new();
    let mut cursor: &Object = object;
    for _ in 0..64 {
        let master_id = cursor
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(Value::as_str)?;
        let master = state.objects.get(master_id)?;
        if master.is_deleted() || master.current_version.is_none() {
            return None;
        }
        chain.push(link_of(master));
        if master.object_type != ObjectType::Instance {
            return Some(PrepCacheKey::InstanceChain { head, chain });
        }
        cursor = master;
    }
    None
}

/// 现算一条前置条目：**逐行复现今日循环的预处理段**（解析＋变换＋包围盒），
pub fn compute_prep_entry(state: &DocumentState, object: &Object) -> PrepEntry {
    let primitive = if object.object_type == ObjectType::Instance {
        match resolve_instance(state, object) {
            Some((master_primitive, transform)) => {
                transform_primitive(master_primitive, &transform)
            }
            None => Primitive::Unsupported {
                reason: "实例的 master 当前不可用".to_owned(),
            },
        }
    } else {
        transform_primitive(parse_object(object), &object.transform)
    };
    let affects_whole_layer = matches!(
        primitive,
        Primitive::Adjustment { .. } | Primitive::Filter { .. } | Primitive::Unsupported { .. }
    );
    let bbox = if affects_whole_layer {
        None
    } else if object.object_type == ObjectType::Instance {
        object_bbox_in(state, object)
    } else {
        crate::object::bbox_of_primitive(&primitive).map(|primary| {
            if let Primitive::Stroke { ref brush, .. } = primitive {
                let cw = f64::from(state.width);
                let ch = f64::from(state.height);
                match brush.symmetry {
                    crate::brush::Symmetry::None => primary,
                    crate::brush::Symmetry::Vertical => primary.union(&Bbox::new(
                        cw - (primary.x + primary.w),
                        primary.y,
                        primary.w,
                        primary.h,
                    )),
                    crate::brush::Symmetry::Horizontal => primary.union(&Bbox::new(
                        primary.x,
                        ch - (primary.y + primary.h),
                        primary.w,
                        primary.h,
                    )),
                }
            } else {
                primary
            }
        })
    };
    let appearance = if matches!(primitive, Primitive::Stroke { .. }) {
        let style_data = if object.object_type == yanshi_core::ObjectType::Instance {
            let mut cur = object;
            for _ in 0..64 {
                let Some(mid) = cur
                    .data
                    .get("master_ref")
                    .and_then(|r| r.get("object_id"))
                    .and_then(serde_json::Value::as_str)
                else {
                    break;
                };
                let Some(next) = state.objects.get(mid) else {
                    break;
                };
                cur = next;
                if cur.object_type != yanshi_core::ObjectType::Instance {
                    break;
                }
            }
            &cur.data
        } else {
            &object.data
        };
        crate::brush::StrokeAppearance::from_data_if_active(style_data)
    } else {
        None
    };
    PrepEntry {
        primitive,
        bbox,
        appearance,
    }
}
