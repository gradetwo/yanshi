//! **RegionBlock 缓存** ✓（设计 §8.4 ✓）—— 命中时直接给**已量化的 u8 显示像素** ✓。

use std::collections::BTreeMap;

/// 区域的标识与版本 ✓（设计的 `coord` / `size` / `version_atom` ✓）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockKey {
    /// 区域原点（整数像素 ✓）。
    pub x: i64,
    /// 区域原点（整数像素 ✓）。
    pub y: i64,
    /// 区域宽（设计 §8.4 的 `size` ✓ —— 在"方形小块"的用法里宽高相等 ✓）。
    pub w: u32,
    /// 区域高 ✓ —— **区域级用法必须有它** ✗：请求的 bbox 会被裁剪到画布内 ✓，
    pub h: u32,
    /// **期 4 `lod`**：取样档位（0 = 全分辨率）。键的 `w`/`h` 是**该档位的输出像素数**
    pub lod: u32,
    /// **★★★ 第 247 轮：**这块字节是**哪个图层范围**渲出来的 ✗ ★★★**
    pub scope: u64,
}

impl BlockKey {
    /// 由浮点 bbox 归一化出键 ✓（取整规则与渲染的像素栅格一致 ✓）。
    pub fn from_bbox(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self::from_bbox_lod(x, y, w, h, 0)
    }

    /// 由浮点 bbox 与 `lod` 档位归一化出键（期 4）：`w`/`h` 是该档位的输出像素数
    pub fn from_bbox_lod(x: f64, y: f64, w: f64, h: f64, lod: u32) -> Self {
        debug_assert!(lod <= 3, "BlockKey::from_bbox_lod: lod 必须 ≤ 3");
        let step = 1u32 << lod;
        Self {
            x: x.round() as i64,
            y: y.round() as i64,
            w: (w.round().max(0.0) as u32).div_ceil(step),
            h: (h.round().max(0.0) as u32).div_ceil(step),
            scope: 0,
            lod,
        }
    }

    /// **把键限定到「只渲染某一层」**✗ ★（**第 247 轮 ✓）
    #[must_use]
    pub fn with_scope(mut self, scope: u64) -> Self {
        self.scope = scope;
        self
    }

    /// **图层 id ⇒ 稳定的 scope 值 ✗**（**FNV-1a 64 ✓，与 `content_hash` 同一套常数 ✓）
    #[must_use]
    pub fn layer_scope(layer_id: &str) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in layer_id.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        if hash == 0 {
            1
        } else {
            hash
        }
    }
}

/// 一块已量化的显示空间像素 ✓（设计 §8.4 ✓）。
#[derive(Clone, Debug)]
pub struct RegionBlock {
    /// 键 ✓。
    pub key: BlockKey,
    /// **显示空间 RGBA8** ✓（这就是"已量化"的那份 ✓）。
    pub data: Vec<u8>,
    /// 内容哈希 ✓（设计字段 ✓；也用作"字节确实一致"的自检 ✓）。
    pub hash: String,
    /// 构建它时的**版本锚**（本项目用 HEAD 序号 ✓）。
    pub version_atom: u64,
    /// 构建时涉及的图层数 ✓（设计字段 ✓，用于观测 ✓）。
    pub layers: u32,
    /// 构建时涉及的对象数 ✓（设计字段 ✓）。
    pub objects: u32,
}

/// 缓存统计 ✓（设计要求可观测 ✓）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionBlockStats {
    /// 命中次数 ✓。
    pub hits: u64,
    /// 未命中次数 ✓。
    pub misses: u64,
    /// 因版本变化被丢弃的块数 ✓。
    pub stale: u64,
    /// 因容量被淘汰的块数 ✓。
    pub evicted: u64,
}

/// **区域字节缓存** ✓（容量按块数计 ✓；`version_atom` 变了即视为失效 ✓）。
#[derive(Debug)]
pub struct RegionBlockCache {
    blocks: BTreeMap<BlockKey, RegionBlock>,
    capacity: usize,
    /// 当前所有块 `data` 字节之和（`put`／`get` 的过期丢弃／`invalidate_before`／
    bytes: usize,
    /// 字节上限（见模块说明）。
    max_bytes: usize,
    stats: RegionBlockStats,
}

/// 区域字节缓存的缺省字节上限：64 MiB（4K 全幅块 33MB 能进一块；8K 全幅块
pub const DEFAULT_REGION_BLOCK_MAX_BYTES: usize = 64 * 1024 * 1024;

impl RegionBlockCache {
    /// 新建 ✓（`capacity` 是**块数**上限 ✓，至少 1 ✓；字节上限取缺省
    pub fn new(capacity: usize) -> Self {
        Self::new_with_byte_budget(capacity, DEFAULT_REGION_BLOCK_MAX_BYTES)
    }

    /// 新建 ✓（块数上限 + 字节上限都显式给；测试用小字节上限证明"有界" ✓）。
    pub fn new_with_byte_budget(capacity: usize, max_bytes: usize) -> Self {
        Self {
            blocks: BTreeMap::new(),
            capacity: capacity.max(1),
            bytes: 0,
            max_bytes: max_bytes.max(1),
            stats: RegionBlockStats::default(),
        }
    }

    /// 统计 ✓。
    pub fn stats(&self) -> RegionBlockStats {
        self.stats
    }

    /// 当前块数 ✓。
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// 当前所有块的字节之和 ✓（C2 预算闸的估算口径之一，见
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// 是否为空 ✓。
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// 取一块 ✓：**版本必须完全一致** ✓，否则视为未命中 ✓
    pub fn get(&mut self, key: BlockKey, version: u64) -> Option<&RegionBlock> {
        if let Ok(path) = std::env::var("YANSHI_REGION_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let present = self.blocks.contains_key(&key);
                let same = self
                    .blocks
                    .get(&key)
                    .map(|b| b.version_atom == version)
                    .unwrap_or(false);
                let _ = writeln!(
                    f,
                    "get key=({},{},{},{}) version={} present={} same={}",
                    key.x, key.y, key.w, key.h, version, present, same
                );
            }
        }
        let fresh = self
            .blocks
            .get(&key)
            .map(|block| block.version_atom == version)
            .unwrap_or(false);
        if fresh {
            self.stats.hits += 1;
            return self.blocks.get(&key);
        }
        if self.blocks.contains_key(&key) {
            if let Some(old) = self.blocks.remove(&key) {
                self.bytes = self.bytes.saturating_sub(old.data.len());
            }
            self.stats.stale += 1;
        }
        self.stats.misses += 1;
        None
    }

    /// 淘汰版本锚最旧的一块（确定性：并列时按键序 ✓，不用 HashMap 的随机序 ✗）。
    fn evict_oldest(&mut self, except: Option<BlockKey>) -> bool {
        let victim = self
            .blocks
            .values()
            .filter(|block| Some(block.key) != except)
            .min_by(|left, right| {
                left.version_atom
                    .cmp(&right.version_atom)
                    .then(left.key.cmp(&right.key))
            })
            .map(|block| block.key);
        match victim {
            Some(key) => {
                if let Some(old) = self.blocks.remove(&key) {
                    self.bytes = self.bytes.saturating_sub(old.data.len());
                }
                self.stats.evicted += 1;
                true
            }
            None => false,
        }
    }

    /// 放一块 ✓（超容量时按**版本最旧**淘汰 ✓；超字节上限时同样淘汰，
    pub fn put(&mut self, block: RegionBlock) {
        if let Ok(path) = std::env::var("YANSHI_REGION_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(
                    f,
                    "put key=({},{},{},{}) version={}",
                    block.key.x, block.key.y, block.key.w, block.key.h, block.version_atom
                );
            }
        }
        if self.blocks.len() >= self.capacity && !self.blocks.contains_key(&block.key) {
            self.evict_oldest(None);
        }
        if let Some(old) = self.blocks.get(&block.key) {
            self.bytes = self.bytes.saturating_sub(old.data.len());
        }
        self.bytes = self.bytes.saturating_add(block.data.len());
        let inserted_key = block.key;
        self.blocks.insert(block.key, block);
        while self.bytes > self.max_bytes && self.blocks.len() > 1 {
            if !self.evict_oldest(Some(inserted_key)) {
                break;
            }
        }
    }

    /// **丢弃所有比给定版本旧的块** ✓（提交之后调用 ✓）。
    pub fn invalidate_before(&mut self, version: u64) -> usize {
        let before = self.blocks.len();
        let mut freed = 0usize;
        self.blocks.retain(|_, block| {
            if block.version_atom >= version {
                true
            } else {
                freed = freed.saturating_add(block.data.len());
                false
            }
        });
        self.bytes = self.bytes.saturating_sub(freed);
        before - self.blocks.len()
    }

    /// 清空 ✓。
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.bytes = 0;
    }
}

/// 内容哈希 ✓（不引入依赖：用 FNV-1a 64 位 ✓，只用于自检与观测 ✓）。
pub fn content_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}")
}

fn layer_fingerprint_with_objects(
    state: &yanshi_core::DocumentState,
    layer: &yanshi_core::Layer,
    objects: &[&yanshi_core::Object],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    layer.id.hash(&mut h);
    layer.updated_by.hash(&mut h);
    layer.blend_mode.hash(&mut h);
    layer.opacity.to_bits().hash(&mut h);
    layer.visible.hash(&mut h);
    layer.clipping_mask.hash(&mut h);
    layer.mask_id.hash(&mut h);
    if let Some(mask) = layer.mask_id.as_deref().and_then(|m| state.masks.get(m)) {
        mask.hash_fingerprint(&mut h);
    }
    for object in objects {
        object.id.hash(&mut h);
        object.z_index.hash(&mut h);
        object.current_version.hash(&mut h);
        for m in object.transform.matrix {
            m.to_bits().hash(&mut h);
        }
        for pivot in object.transform.pivot {
            pivot.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// **★ 区域指纹 ✓ ★**（第 465 轮 ✓，#1 第一期重构为每层子哈希结构）：
pub fn layer_fingerprint(state: &yanshi_core::DocumentState, layer: &yanshi_core::Layer) -> u64 {
    let mut objects: Vec<&yanshi_core::Object> = state
        .objects
        .values()
        .filter(|o| o.layer_id == layer.id && o.deleted_by.is_none())
        .collect();
    if !objects.is_sorted_by(|a, b| a.id <= b.id) {
        objects.sort_by(|a, b| a.id.cmp(&b.id));
    }
    layer_fingerprint_with_objects(state, layer, &objects)
}

/// **文档指纹**：色彩空间＋底色＋各层子哈希（按层 id 排序）＋选区集合。
pub fn region_fingerprint(state: &yanshi_core::DocumentState) -> u64 {
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}", state.color_space).hash(&mut h);
    format!("{:?}", state.background).hash(&mut h);

    // `state.layers` 与 `state.objects` 均为按 id 排序的 BTreeMap：
    // 单次 O(N) 按 layer_id 分组，避免对 L 个层做 O(L*N) 全表重扫。
    let mut layers: Vec<&yanshi_core::Layer> = state
        .layers
        .values()
        .filter(|layer| layer.deleted_by.is_none())
        .collect();
    if !layers.is_sorted_by(|a, b| a.id <= b.id) {
        layers.sort_by(|a, b| a.id.cmp(&b.id));
    }
    let mut by_layer: HashMap<&str, Vec<&yanshi_core::Object>> =
        HashMap::with_capacity(layers.len());
    for object in state.objects.values() {
        if object.deleted_by.is_none() {
            by_layer
                .entry(object.layer_id.as_str())
                .or_default()
                .push(object);
        }
    }
    for layer in layers {
        if let Some(objects) = by_layer.get_mut(layer.id.as_str()) {
            if !objects.is_sorted_by(|a, b| a.id <= b.id) {
                objects.sort_by(|a, b| a.id.cmp(&b.id));
            }
            layer_fingerprint_with_objects(state, layer, objects).hash(&mut h);
        } else {
            layer_fingerprint_with_objects(state, layer, &[]).hash(&mut h);
        }
    }

    if state.selections.is_empty() {
        let empty: &[String] = &[];
        empty.hash(&mut h);
    } else {
        let mut selections: Vec<String> = state
            .selections
            .values()
            .map(|selection| format!("{selection:?}"))
            .collect();
        selections.sort();
        selections.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
#[path = "region_block_tests.rs"]
mod tests;
