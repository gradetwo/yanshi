//! WASM 端 BlobStore 外部化到宿主（bake 二期第 4 项）。

#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
use yanshi_core::blob::{BlobEntry, BlobStore};
use yanshi_core::error::{ErrorCode, ErrorContext, Result, YanshiError};
use yanshi_core::BlobHash;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// 宿主侧 blob 后端：`HostBlobStore` 与宿主之间的唯一边界。
pub trait HostBlobBackend: Send + Sync {
    /// 按给定哈希键存字节（幂等：同键重复存入不产生第二份）。
    fn put_bytes(&self, hash: &str, bytes: &[u8]);
    /// 按哈希取字节；缺失返回 `None`（不报错，缺失由调用方定性）。
    fn get_bytes(&self, hash: &str) -> Option<Vec<u8>>;
    /// 是否存在该哈希。
    fn has(&self, hash: &str) -> bool;
    /// 字节数；缺失返回 `None`（不取全量字节）。
    fn size(&self, hash: &str) -> Option<u64>;
    /// 全部哈希键（排序不作保证，调用方如需有序自行排序）。
    fn list_hashes(&self) -> Vec<String>;
    /// 删除；返回是否真的删掉了一份。
    fn remove(&self, hash: &str) -> bool;
    /// 条数。
    fn count(&self) -> usize;
}

/// 宿主侧 blob 存储：实现 [`BlobStore`]，字节只活在宿主后端里。
pub struct HostBlobStore {
    backend: Arc<dyn HostBlobBackend>,
}

impl HostBlobStore {
    /// 新建：`wasm32` 用 JS 宿主后端，其余目标用进程内替身后端。
    pub fn new() -> Self {
        #[cfg(target_arch = "wasm32")]
        let backend: Arc<dyn HostBlobBackend> = Arc::new(JsHostBackend);
        #[cfg(not(target_arch = "wasm32"))]
        let backend: Arc<dyn HostBlobBackend> = Arc::new(MemoryHostBackend::default());
        Self { backend }
    }

    /// 注入指定后端（测试故障注入与嵌入宿主用；`Kernel::new` 仍走 [`HostBlobStore::new`]）。
    pub fn with_backend(backend: Arc<dyn HostBlobBackend>) -> Self {
        Self { backend }
    }

    /// 条数（宿主后端 `count` 的直通；`KernelStats.blobs` 的来源）。
    pub fn len(&self) -> usize {
        self.backend.count()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 后端名（可观测性用：`wasm32` 为 `"host_js"`，其余目标为
    pub fn backend_name(&self) -> &'static str {
        #[cfg(target_arch = "wasm32")]
        return "host_js";
        #[cfg(not(target_arch = "wasm32"))]
        return "host_memory_backend";
    }
}

impl Default for HostBlobStore {
    fn default() -> Self {
        Self::new()
    }
}

fn missing_blob(hash: &BlobHash) -> YanshiError {
    YanshiError::new(
        ErrorCode::ReferenceNotFound,
        ErrorContext::detail(format!("blob {hash} 不存在")),
    )
    .with_blob(hash.to_string())
}

impl BlobStore for HostBlobStore {
    fn put(&self, bytes: &[u8]) -> Result<BlobHash> {
        let hash = BlobHash::from_bytes(bytes);
        self.backend.put_bytes(hash.as_str(), bytes);
        Ok(hash)
    }

    fn get(&self, hash: &BlobHash) -> Result<Vec<u8>> {
        if !self.backend.has(hash.as_str()) {
            return Err(missing_blob(hash));
        }
        let bytes = self
            .backend
            .get_bytes(hash.as_str())
            .ok_or_else(|| missing_blob(hash))?;
        let actual = BlobHash::from_bytes(&bytes);
        if actual != *hash {
            return Err(YanshiError::new(
                ErrorCode::PreconditionFailed,
                ErrorContext::detail(format!(
                    "宿主返回内容与哈希不符：请求 {hash}，实得 {actual}（不按缺失处理）"
                )),
            )
            .with_blob(hash.to_string()));
        }
        Ok(bytes)
    }

    fn exists(&self, hash: &BlobHash) -> bool {
        self.backend.has(hash.as_str())
    }

    fn size(&self, hash: &BlobHash) -> Option<u64> {
        self.backend.size(hash.as_str())
    }

    fn list(&self) -> Result<Vec<BlobEntry>> {
        let mut entries = Vec::new();
        for hash_str in self.backend.list_hashes() {
            let Ok(hash) = hash_str.parse::<BlobHash>() else {
                continue;
            };
            entries.push(BlobEntry {
                size: self.backend.size(&hash_str).unwrap_or(0),
                created_at: 0,
                blob_hash: hash,
            });
        }
        entries.sort_by(|left, right| left.blob_hash.cmp(&right.blob_hash));
        Ok(entries)
    }

    fn remove(&self, hash: &BlobHash) -> Result<bool> {
        Ok(self.backend.remove(hash.as_str()))
    }
}

/// 非 `wasm32` 目标的进程内替身后端：仅供 Native 测试与宿主占位。
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub struct MemoryHostBackend {
    entries: Mutex<BTreeMap<String, Vec<u8>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl HostBlobBackend for MemoryHostBackend {
    fn put_bytes(&self, hash: &str, bytes: &[u8]) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hash.to_owned(), bytes.to_vec());
    }

    fn get_bytes(&self, hash: &str) -> Option<Vec<u8>> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(hash)
            .cloned()
    }

    fn has(&self, hash: &str) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(hash)
    }

    fn size(&self, hash: &str) -> Option<u64> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(hash)
            .map(|bytes| bytes.len() as u64)
    }

    fn list_hashes(&self) -> Vec<String> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    fn remove(&self, hash: &str) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(hash)
            .is_some()
    }

    fn count(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// `wasm32` 目标的 JS 宿主后端：字节活在 JS 堆里，不进 WASM 线性内存。
#[cfg(target_arch = "wasm32")]
pub struct JsHostBackend;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(inline_js = r#"
// Host blob store (see host_blob.rs): bytes live in the JS heap, never in
// WASM linear memory. Default backend is one Map keyed by content hash.
// A page may install a full replacement by assigning
// globalThis.__yanshiHostBlobStore = { put, has, get, size, list, remove, count };
// an incomplete object is ignored with a single console warning (never
// half-delegated: a put into one store must never be read from another).
let __yanshi_host_blob_map = null;
let __yanshi_host_blob_warned = false;
function __yanshi_host_blob_default_map() {
  if (__yanshi_host_blob_map === null) { __yanshi_host_blob_map = new Map(); }
  return __yanshi_host_blob_map;
}
function __yanshi_host_blob_custom() {
  try {
    const s = globalThis.__yanshiHostBlobStore;
    if (!s) return null;
    const methods = ['put', 'has', 'get', 'size', 'list', 'remove', 'count'];
    for (const m of methods) {
      if (typeof s[m] !== 'function') {
        if (!__yanshi_host_blob_warned) {
          __yanshi_host_blob_warned = true;
          try { console.warn('[yanshi] __yanshiHostBlobStore incomplete (missing ' + m + '); using default Map store'); } catch (_) {}
        }
        return null;
      }
    }
    return s;
  } catch (_) { return null; }
}
export function __yanshi_host_blob_put(hash, bytes) {
  // Copy: the incoming view aliases WASM linear memory, which may grow.
  const copy = bytes.slice();
  const s = __yanshi_host_blob_custom();
  if (s) { s.put(hash, copy); return; }
  __yanshi_host_blob_default_map().set(hash, copy);
}
export function __yanshi_host_blob_has(hash) {
  const s = __yanshi_host_blob_custom();
  if (s) return !!s.has(hash);
  return __yanshi_host_blob_default_map().has(hash);
}
export function __yanshi_host_blob_get(hash) {
  // Only called when has() is true (see HostBlobStore::get); an empty
  // array here is defensive and fails Rust-side hash verification unless
  // the requested hash really is the empty blob's hash.
  const s = __yanshi_host_blob_custom();
  if (s) { const v = s.get(hash); return (v instanceof Uint8Array) ? v : new Uint8Array(0); }
  const v = __yanshi_host_blob_default_map().get(hash);
  return v ? v : new Uint8Array(0);
}
export function __yanshi_host_blob_size(hash) {
  const s = __yanshi_host_blob_custom();
  if (s) { const n = Number(s.size(hash)); return Number.isFinite(n) ? n : -1; }
  const v = __yanshi_host_blob_default_map().get(hash);
  return v ? v.byteLength : -1;
}
export function __yanshi_host_blob_list() {
  const s = __yanshi_host_blob_custom();
  if (s) { const v = s.list(); return JSON.stringify(Array.isArray(v) ? v : []); }
  return JSON.stringify(Array.from(__yanshi_host_blob_default_map().keys()));
}
export function __yanshi_host_blob_remove(hash) {
  const s = __yanshi_host_blob_custom();
  if (s) return !!s.remove(hash);
  return __yanshi_host_blob_default_map().delete(hash);
}
export function __yanshi_host_blob_count() {
  const s = __yanshi_host_blob_custom();
  if (s) { const n = Number(s.count()); return Number.isFinite(n) ? n : 0; }
  return __yanshi_host_blob_default_map().size;
}
"#)]
extern "C" {
    /// 宿主存入（JS 侧必须拷贝入参视图，见 `inline_js` 注释）。
    #[wasm_bindgen(js_name = __yanshi_host_blob_put)]
    fn js_host_blob_put(hash: &str, bytes: &[u8]);
    /// 宿主是否存在该哈希。
    #[wasm_bindgen(js_name = __yanshi_host_blob_has)]
    fn js_host_blob_has(hash: &str) -> bool;
    /// 宿主取字节（仅 `has` 为真时调用）。
    #[wasm_bindgen(js_name = __yanshi_host_blob_get)]
    fn js_host_blob_get(hash: &str) -> Vec<u8>;
    /// 宿主字节数，缺失为 `-1`。
    #[wasm_bindgen(js_name = __yanshi_host_blob_size)]
    fn js_host_blob_size(hash: &str) -> f64;
    /// 宿主全部哈希键的 JSON 字符串数组。
    #[wasm_bindgen(js_name = __yanshi_host_blob_list)]
    fn js_host_blob_list() -> String;
    /// 宿主删除，返回是否真的删掉了一份。
    #[wasm_bindgen(js_name = __yanshi_host_blob_remove)]
    fn js_host_blob_remove(hash: &str) -> bool;
    /// 宿主条数。
    #[wasm_bindgen(js_name = __yanshi_host_blob_count)]
    fn js_host_blob_count() -> f64;
}

#[cfg(target_arch = "wasm32")]
impl HostBlobBackend for JsHostBackend {
    fn put_bytes(&self, hash: &str, bytes: &[u8]) {
        js_host_blob_put(hash, bytes);
    }

    fn get_bytes(&self, hash: &str) -> Option<Vec<u8>> {
        if !js_host_blob_has(hash) {
            return None;
        }
        Some(js_host_blob_get(hash))
    }

    fn has(&self, hash: &str) -> bool {
        js_host_blob_has(hash)
    }

    fn size(&self, hash: &str) -> Option<u64> {
        let size = js_host_blob_size(hash);
        if size < 0.0 {
            None
        } else {
            Some(size as u64)
        }
    }

    fn list_hashes(&self) -> Vec<String> {
        serde_json::from_str(&js_host_blob_list()).unwrap_or_default()
    }

    fn remove(&self, hash: &str) -> bool {
        js_host_blob_remove(hash)
    }

    fn count(&self) -> usize {
        js_host_blob_count().max(0.0) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap as Map;
    use std::sync::Mutex as Lock;

    /// 测试用宿主后端：进程内 `HashMap`，与生产 JS 后端同一 trait 边界。
    #[derive(Default)]
    struct TestBackend {
        entries: Lock<Map<String, Vec<u8>>>,
    }

    impl HostBlobBackend for TestBackend {
        fn put_bytes(&self, hash: &str, bytes: &[u8]) {
            self.entries
                .lock()
                .expect("测试后端锁未中毒")
                .insert(hash.to_owned(), bytes.to_vec());
        }

        fn get_bytes(&self, hash: &str) -> Option<Vec<u8>> {
            self.entries
                .lock()
                .expect("测试后端锁未中毒")
                .get(hash)
                .cloned()
        }

        fn has(&self, hash: &str) -> bool {
            self.entries
                .lock()
                .expect("测试后端锁未中毒")
                .contains_key(hash)
        }

        fn size(&self, hash: &str) -> Option<u64> {
            self.entries
                .lock()
                .expect("测试后端锁未中毒")
                .get(hash)
                .map(|bytes| bytes.len() as u64)
        }

        fn list_hashes(&self) -> Vec<String> {
            self.entries
                .lock()
                .expect("测试后端锁未中毒")
                .keys()
                .cloned()
                .collect()
        }

        fn remove(&self, hash: &str) -> bool {
            self.entries
                .lock()
                .expect("测试后端锁未中毒")
                .remove(hash)
                .is_some()
        }

        fn count(&self) -> usize {
            self.entries.lock().expect("测试后端锁未中毒").len()
        }
    }

    /// 撒谎的宿主后端：`has` 为真但 `get` 返回另一份字节。
    struct LyingBackend;

    impl HostBlobBackend for LyingBackend {
        fn put_bytes(&self, _hash: &str, _bytes: &[u8]) {}

        fn get_bytes(&self, _hash: &str) -> Option<Vec<u8>> {
            Some(b"not the bytes you asked for".to_vec())
        }

        fn has(&self, _hash: &str) -> bool {
            true
        }

        fn size(&self, _hash: &str) -> Option<u64> {
            Some(27)
        }

        fn list_hashes(&self) -> Vec<String> {
            Vec::new()
        }

        fn remove(&self, _hash: &str) -> bool {
            false
        }

        fn count(&self) -> usize {
            1
        }
    }

    #[test]
    fn host_store_roundtrip_is_content_addressed() {
        let store = HostBlobStore::with_backend(Arc::new(TestBackend::default()));
        assert!(store.is_empty());
        let first = store.put(b"same").unwrap();
        let again = store.put(b"same").unwrap();
        let other = store.put(b"other").unwrap();
        assert_eq!(first, again, "同内容重复 put 必须返回同一哈希");
        assert_ne!(first, other);
        assert_eq!(store.get(&first).unwrap(), b"same");
        assert!(store.exists(&first));
        assert_eq!(store.size(&first), Some(4));
        assert_eq!(store.len(), 2);
        assert_eq!(store.list().unwrap().len(), 2);
        assert_eq!(store.put_cache(b"same").unwrap(), first);
        assert!(store.remove(&other).unwrap());
        assert!(!store.exists(&other));
        assert!(!store.remove(&other).unwrap());
    }

    #[test]
    fn host_store_missing_is_reference_not_found() {
        let store = HostBlobStore::with_backend(Arc::new(TestBackend::default()));
        let missing = BlobHash::from_bytes(b"never stored");
        assert!(!store.exists(&missing));
        assert_eq!(store.size(&missing), None);
        assert_eq!(
            store.get(&missing).unwrap_err().code,
            ErrorCode::ReferenceNotFound
        );
    }

    #[test]
    fn host_store_hash_mismatch_is_not_missing() {
        let store = HostBlobStore::with_backend(Arc::new(LyingBackend));
        let requested = BlobHash::from_bytes(b"whatever the caller wanted");
        let error = store.get(&requested).unwrap_err();
        assert_eq!(
            error.code,
            ErrorCode::PreconditionFailed,
            "宿主返回内容与哈希不符时，必须报 precondition_failed，而不是 reference_not_found"
        );
        assert!(
            error.to_string().contains(requested.as_str()),
            "错误里必须同时写明请求哈希：{error}"
        );
    }
}
