//! `.yanshi` 工程包导入/导出与可重放证明缓存（由 `service.rs` 拆分）。

use super::*;

/// **一次工程包导出的统计** ✓（第 1331 轮的定案暴露了需求 ✓）：
#[derive(Debug, Clone, Default)]
pub struct ExportStats {
    /// 装进包里的位图个数 ✓（**∴ `include_bitmaps: false`✗ 时只装"无法证明可重放"✗ 的 ✓**）。
    pub blob_count: usize,
    /// 位图**裸字节**之和 ✓。
    pub blob_bytes_plain: usize,
    /// 位图**压缩后**字节之和 ✓（**∴ 它决定包体积 ✓**）。
    pub blob_bytes_packed: usize,
    /// **被"可重放证明"省掉**的位图个数 ✓（= 重放后哈希一致 ⇒ 不装 ✓）。
    pub omitted: usize,
    /// **没有可重放配方** ⇒ 照装 ✓ 的个数（笔刷读画布／非笔刷来源 ✓）。
    pub kept_no_recipe: usize,
    /// **`kept_no_recipe` 为什么成立** ✓，按位图分类计数（第 230 轮 ✓，为 CI 独有红定位 ✓）。
    pub kept_no_recipe_reasons: std::collections::BTreeMap<&'static str, usize>,
    /// **有配方但重放对不上** ⇒ 照装 ✓ 的个数（宁可包大，也要能打开 ✓）。
    pub kept_mismatch: usize,
    /// **引用了但存储里没有** ✗ 的**本体**位图个数（第 70 轮 ✓，真实用户报告 ✓）。
    pub kept_missing: usize,
    /// **缺本体 blob 的具体清单** ✓（哪些本体位图没装进包 ✓）—— **必须报出来** ✗，静默就是撒谎 ✓。
    pub missing: Vec<String>,
    /// **缺本体 blob 的个数** ✓（B2 ✓）：引用了但存储里没有的本体位图数 ✓。
    pub missing_body: usize,
    /// **缺派生 tile 的个数** ✓（B2 ✓）：引用了但存储里没有的派生 tile 索引数 ✓。
    pub missing_derived: usize,
    /// **按设计未装包的派生 tile 数** ✓（B 期项 7/8，出口侧口径）：
    pub derived_not_packaged: usize,
    /// **bake frontier 口径**（第二轮第 9 条）：`blob_bundle_mode="frontier"`
    pub frontier_omitted_historical_blobs: usize,
}

type ExportProofKey = (String, String, String, String);
type ExportProofCache = std::sync::Mutex<std::collections::HashSet<ExportProofKey>>;
static EXPORT_PROOF_CACHE: std::sync::OnceLock<ExportProofCache> = std::sync::OnceLock::new();

pub(super) fn export_proof_cache() -> &'static ExportProofCache {
    EXPORT_PROOF_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

pub(super) fn export_proof_key(
    workspace: &Workspace,
    source: &serde_json::Value,
    hash: &yanshi_core::BlobHash,
) -> Option<ExportProofKey> {
    let brush_name = source.get("brush").and_then(serde_json::Value::as_str)?;
    let file = if brush_name.ends_with(".myb") {
        brush_name.to_owned()
    } else {
        format!("{brush_name}.myb")
    };
    let path = workspace.resolve_asset("brush", &file).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let brush_hash = yanshi_core::BlobHash::from_bytes(&bytes);
    Some((
        env!("CARGO_PKG_VERSION").to_owned(),
        serde_json::Value::to_string(source),
        brush_hash.to_string(),
        hash.to_string(),
    ))
}

pub(super) fn export_proof_lookup(key: &ExportProofKey) -> bool {
    export_proof_cache()
        .lock()
        .map(|guard| guard.contains(key))
        .unwrap_or(false)
}

pub(super) const MAX_EXPORT_PROOF_ENTRIES: usize = 4096;

pub(super) fn export_proof_remember(key: &ExportProofKey) {
    if let Ok(mut guard) = export_proof_cache().lock() {
        if guard.len() >= MAX_EXPORT_PROOF_ENTRIES && !guard.contains(key) {
            guard.clear();
        }
        guard.insert(key.clone());
    }
}

impl Workspace {
    /// **导入一个 `.yanshi` 工程包** ✓（真实用户报过的另一半 ✓：导出有了 ✓，导入一直没有 ✗）。
    pub(super) fn effective_bake_blobs_in_package(
        atoms_text: &str,
    ) -> (Vec<yanshi_core::Atom>, Vec<yanshi_core::bake::BakeBlobRef>) {
        let mut atoms: Vec<yanshi_core::Atom> = Vec::new();
        let mut fallback: Vec<yanshi_core::bake::BakeBlobRef> = Vec::new();
        for line in atoms_text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<yanshi_core::Atom>(line) {
                Ok(atom) => atoms.push(atom),
                Err(_) => {
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                        let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                        if kind == "bake_document" {
                            let payload = value.get("payload");
                            let seq = value.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
                            if let Some(layers) = payload
                                .and_then(|p| p.get("layers"))
                                .and_then(|v| v.as_array())
                            {
                                for entry in layers {
                                    let layer_id = entry
                                        .get("layer_id")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_owned();
                                    let blob_hash = entry
                                        .get("blob_hash")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_owned();
                                    let up_to_seq = entry
                                        .get("up_to_seq")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(0);
                                    let flatten_mask = entry
                                        .get("flatten_mask")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    if !layer_id.is_empty() && !blob_hash.is_empty() {
                                        fallback.push(yanshi_core::bake::BakeBlobRef {
                                            layer_id,
                                            bake_seq: seq,
                                            up_to_seq,
                                            blob_hash,
                                            flatten_mask,
                                        });
                                    }
                                }
                            }
                        } else if kind == "bake_layer" {
                            let payload = value.get("payload");
                            let layer_id = payload
                                .and_then(|payload| payload.get("layer_id"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_owned();
                            let blob_hash = payload
                                .and_then(|payload| payload.get("blob_hash"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_owned();
                            let up_to_seq = payload
                                .and_then(|payload| payload.get("up_to_seq"))
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            let flatten_mask = payload
                                .and_then(|payload| payload.get("flatten_mask"))
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let seq = value.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
                            if !layer_id.is_empty() && !blob_hash.is_empty() {
                                fallback.push(yanshi_core::bake::BakeBlobRef {
                                    layer_id,
                                    bake_seq: seq,
                                    up_to_seq,
                                    blob_hash,
                                    flatten_mask,
                                });
                            }
                        }
                    }
                }
            }
        }
        let suppressed = yanshi_core::fold::compute_suppressed(&atoms);
        let mut latest: std::collections::BTreeMap<String, (u64, u64, String, bool)> =
            std::collections::BTreeMap::new();
        for atom in &atoms {
            if !yanshi_core::bake::is_bake_kind(atom.kind) || suppressed.contains(&atom.id) {
                continue;
            }
            if atom.kind == yanshi_core::AtomKind::BakeDocument {
                for (layer_id, up_to_seq, blob_hash, flatten_mask) in
                    yanshi_core::bake::bake_document_entries(atom)
                {
                    let entry = latest
                        .entry(layer_id)
                        .or_insert((0, 0, String::new(), false));
                    if atom.seq >= entry.0 {
                        *entry = (atom.seq, up_to_seq, blob_hash, flatten_mask);
                    }
                }
                continue;
            }
            let Some(layer_id) = atom.payload.get("layer_id").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(blob_hash) = atom.payload.get("blob_hash").and_then(|v| v.as_str()) else {
                continue;
            };
            let up_to_seq = atom
                .payload
                .get("up_to_seq")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let flatten_mask = atom
                .payload
                .get("flatten_mask")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let entry = latest
                .entry(layer_id.to_owned())
                .or_insert((0, 0, String::new(), false));
            if atom.seq >= entry.0 {
                *entry = (atom.seq, up_to_seq, blob_hash.to_owned(), flatten_mask);
            }
        }
        let mut out: Vec<yanshi_core::bake::BakeBlobRef> = latest
            .into_iter()
            .map(
                |(layer_id, (bake_seq, up_to_seq, blob_hash, flatten_mask))| {
                    yanshi_core::bake::BakeBlobRef {
                        layer_id,
                        bake_seq,
                        up_to_seq,
                        blob_hash,
                        flatten_mask,
                    }
                },
            )
            .collect();
        out.extend(fallback);
        (atoms, out)
    }

    /// 导入工程包（默认口径：缺有效压平基底 Blob 时直接拒绝导入；
    pub fn import_project(&mut self, bytes: &[u8], requested: Option<&str>) -> Result<Value> {
        self.import_project_with_policy(bytes, requested, "error")
    }

    /// 带缺失 Blob 策略的导入（第二轮第 4 条）：`missing_blob_policy` 缺省
    pub fn import_project_with_policy(
        &mut self,
        bytes: &[u8],
        requested: Option<&str>,
        missing_blob_policy: &str,
    ) -> Result<Value> {
        if !matches!(missing_blob_policy, "error" | "replay_and_heal") {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "missing_blob_policy 只接受 error（默认）或 replay_and_heal"
            ));
        }
        crate::file_source::check_size(
            "工程包",
            bytes.len(),
            crate::file_source::max_upload_bytes(),
        )?;
        let Some(persist) = self.persist.clone() else {
            return Err(crate::tools::err_detail!(
                PreconditionFailed,
                "工程包导入需要落盘工作区（启动时给 --root）⇒ 纯内存模式没有地方放它"
            ));
        };
        persist.ensure_writable("导入工程包")?;
        let entries = crate::archive::read_tar(bytes)?;
        let entry_count = entries.len();
        let mut atoms_text: Option<String> = None;
        let mut meta_text: Option<String> = None;
        let mut render: Option<(u64, Vec<u8>)> = None;
        let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut blob_encoding: Option<String> = None;
        for entry in entries {
            let path = entry.path;
            let bytes = entry.bytes;
            if path == "atoms.jsonl" {
                atoms_text = Some(
                    String::from_utf8(bytes)
                        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
                );
            } else if path == "meta.json" {
                meta_text = Some(
                    String::from_utf8(bytes)
                        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
                );
            } else if path == "render.png" {
                void_seq(&mut render, 0, bytes);
            } else if path == "render.seq" {
                let text = String::from_utf8_lossy(&bytes);
                if let Ok(seq) = text.trim().parse::<u64>() {
                    if let Some((_, png)) = render.take() {
                        render = Some((seq, png));
                    } else {
                        render = Some((seq, Vec::new()));
                    }
                }
            } else if path == "blobs.encoding" {
                blob_encoding = Some(String::from_utf8_lossy(&bytes).trim().to_owned());
            } else if let Some(rest) = path.strip_prefix("blobs/sha256/") {
                if let Some(hex) = rest.rsplit('/').next() {
                    blobs.push((hex.to_ascii_lowercase(), bytes));
                }
            }
            names.push(path);
        }
        let Some(atoms_text) = atoms_text else {
            crate::tools::bail_invalid!(
                "这不是一个工程包：里面没有 atoms.jsonl ⇒ 实际内容：{}",
                names.join(" / ")
            );
        };
        let meta: Option<DocumentMeta> = match &meta_text {
            Some(text) => Some(serde_json::from_str(text).map_err(|error| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("包里的 meta.json 解析不了：{error}")
                )
            })?),
            None => None,
        };
        let doc_id = requested
            .map(str::to_owned)
            .or_else(|| meta.as_ref().map(|m| m.doc_id.clone()))
            .ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    "既没给 doc_id，包里也没有 meta.json ⇒ 无法确定要导入成哪个文档"
                )
            })?;
        if self.document_exists(&doc_id) {
            return Err(crate::tools::err_detail!(Conflict, format!("文档 {doc_id} 已经存在 ⇒ **不会覆盖** ✗ ⇒ 请换一个 doc_id（或先把它删掉 / 移走 ✓）" )));
        }
        if !blobs.is_empty() {
            match blob_encoding.as_deref() {
                Some(PACKAGE_BLOB_ENCODING) => {}
                Some(other) => {
                    crate::tools::bail_invalid!("包里的 blobs.encoding 是「{other}」⇒ 这个版本只认「{PACKAGE_BLOB_ENCODING}」⇒ 拒绝导入（硬猜会把坏字节悄悄导入 ✗）" );
                }
                None => {
                    crate::tools::bail_invalid!("包里有 {} 个 blob，却没有 blobs.encoding ⇒ 拒绝导入 ✗：不猜编码（默认按明文读会把「字节解释错了」变成「看起来导入成功」✗）。本版本导出的包一律带 `blobs.encoding: {PACKAGE_BLOB_ENCODING}` ✓", blobs.len() );
                }
            }
        }
        let mut restored = 0usize;
        let is_zlib = blob_encoding.as_deref() == Some(PACKAGE_BLOB_ENCODING);
        for (hex, blob_bytes) in blobs {
            let plain: Vec<u8> = if is_zlib {
                yanshi_render::png::zlib_decompress(&blob_bytes).ok_or_else(|| {
                    crate::tools::err_detail!(InvalidArgument, format!("工程包里的 blob {hex} 声明是 zlib，但解不开（流坏了或被截断）⇒ 拒绝导入" ))
                })?
            } else {
                blob_bytes
            };
            let hash = self.store.put(&plain)?;
            if hash.hex().to_ascii_lowercase() != hex {
                crate::tools::bail_invalid!(
                    "工程包里的 blob 坏了：路径写着 {hex}，但内容的哈希是 {} ⇒ 拒绝导入",
                    hash.hex()
                );
            }
            restored += 1;
        }
        let (baked_blobs_healed, replayed_ms, replayed_atom_count) = {
            let store = self.store();
            let (all_atoms, effective_bakes) = Self::effective_bake_blobs_in_package(&atoms_text);
            let mut missing: Vec<yanshi_core::bake::BakeBlobRef> = Vec::new();
            for bake in &effective_bakes {
                let hash: yanshi_core::BlobHash = match bake.blob_hash.parse() {
                    Ok(hash) => hash,
                    Err(_) => continue,
                };
                if !store.exists(&hash) {
                    missing.push(bake.clone());
                }
            }
            if !missing.is_empty() && missing_blob_policy == "error" {
                let list = missing
                    .iter()
                    .map(|bake| {
                        format!(
                            "图层 {} bake_seq {} blob {}",
                            bake.layer_id, bake.bake_seq, bake.blob_hash
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("；");
                return Err(crate::tools::err_detail!(ReferenceNotFound, format!("工程包缺有效压平基底 Blob ⇒ 拒绝导入（missing_blob_policy=error）：{list} ⇒ 用 missing_blob_policy=replay_and_heal 从原子日志重放自愈，或经 put_blob 上传 Blob 后重试" )));
            }
            let mut healed: Vec<serde_json::Value> = Vec::new();
            let mut replayed_atom_count = 0usize;
            let started = std::time::Instant::now();
            if missing_blob_policy == "replay_and_heal" {
                for bake in &missing {
                    let subset: Vec<yanshi_core::Atom> = all_atoms
                        .iter()
                        .filter(|atom| {
                            atom.seq <= bake.up_to_seq
                                && !(yanshi_core::bake::is_bake_kind(atom.kind)
                                    && atom.seq == bake.bake_seq)
                        })
                        .cloned()
                        .collect();
                    replayed_atom_count += subset.len();
                    let mut temp = crate::document::Document::open(
                        std::sync::Arc::clone(&store),
                        format!("__import_heal_{}", bake.layer_id),
                        subset,
                        crate::document::DocumentSettings::default(),
                    )?;
                    let (w, h, rgba) =
                        temp.render_layer_bake_base(&bake.layer_id, bake.flatten_mask)?;
                    let png = yanshi_render::png::encode_png(w, h, &rgba).ok_or_else(|| {
                        crate::tools::err_detail!(
                            InvalidArgument,
                            "导入自愈 PNG 编码失败 ⇒ 拒绝导入"
                        )
                    })?;
                    let actual_hash = yanshi_core::BlobHash::from_bytes(&png);
                    if actual_hash.to_string() != bake.blob_hash {
                        return Err(crate::tools::err_detail!(PreconditionFailed, format!("导入自愈哈希不一致（strict）：图层 {} bake_seq {} 期望 {}，重建 {} ⇒ 拒绝写入与导入", bake.layer_id, bake.bake_seq, bake.blob_hash, actual_hash )));
                    }
                    store.put(&png)?;
                    healed.push(serde_json::json!({
                        "layer_id": bake.layer_id,
                        "bake_seq": bake.bake_seq,
                        "blob_hash": bake.blob_hash,
                    }));
                }
            }
            (healed, started.elapsed().as_millis(), replayed_atom_count)
        };
        let dir = persist.doc_dir(&doc_id);
        persist.close_journal_handle(&doc_id);
        std::fs::create_dir_all(&dir).map_err(|error| {
            crate::tools::err_detail!(
                PreconditionFailed,
                format!("建不了文档目录 {}：{error}", dir.display())
            )
        })?;
        std::fs::write(dir.join("atoms.jsonl"), atoms_text.as_bytes()).map_err(|error| {
            crate::tools::err_detail!(PreconditionFailed, format!("写不进原子日志：{error}"))
        })?;
        if let Some(meta) = &meta {
            let mut meta = meta.clone();
            meta.doc_id = doc_id.clone();
            meta.tokens.clear();
            persist.save_meta(&meta)?;
        }
        if let Some((seq, png)) = &render {
            if !png.is_empty() {
                let _ = persist.save_render(&doc_id, *seq, png);
            }
        }
        self.open_document(&doc_id)?;
        let replayed = self
            .document(&doc_id)
            .map(|document| document.replayed_blobs())
            .unwrap_or(0);
        let unreplayable = self
            .document(&doc_id)
            .map(|document| document.unreplayable_blobs())
            .unwrap_or(0);
        let atom_count = atoms_text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        let restored_layers: Vec<String> = self
            .document(&doc_id)
            .map(|document| {
                document
                    .state()
                    .layers
                    .keys()
                    .map(|id| id.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        Ok(json!({
            "doc_id": doc_id,
            "atoms": atom_count,
            "blobs": restored,
            "blobs_replayed": replayed,
            "blobs_unreplayable": unreplayable,
            "missing_blob_policy": missing_blob_policy,
            "baked_blobs_healed": baked_blobs_healed,
            "replayed_ms": replayed_ms,
            "replayed_atom_count": replayed_atom_count,
            "entries": entry_count,
            "had_render": render.is_some(),
            "layers": restored_layers,
            "layers_count": restored_layers.len(),
            "note": "`layers` 是**实际恢复**的图层名（不是包里有几个）⇒ 若它为空或少于预期，说明结构没恢复全 ✗",
            "hint": "已导入并打开 ⇒ 可用 get_document / render_region 核对；原文档未被触碰 ✓",
        }))
    }

    /// **把省掉的"可重放位图"按日志重跑回来** ✓（`export_project` 的另一半 ✓）。
    pub(super) fn materialize_pending_replayable_blobs(
        &mut self,
        doc_id: &str,
    ) -> Result<(usize, usize)> {
        let store = self.store();
        let (pending, mut unreplayable): (Vec<(yanshi_core::BlobHash, serde_json::Value)>, usize) = {
            let Some(document) = self.document(doc_id) else {
                return Ok((0, 0));
            };
            let mut pending = Vec::new();
            let mut unreplayable = 0usize;
            let mut checked_existing = std::collections::HashSet::new();
            for atom in document.log().iter() {
                let payload = &atom.payload;
                let Some(hash_text) = payload
                    .get("bitmap")
                    .and_then(|bitmap| bitmap.get("blob_hash"))
                    .and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                let Ok(hash) = hash_text.parse::<yanshi_core::BlobHash>() else {
                    continue;
                };
                if checked_existing.contains(&hash) {
                    continue;
                }
                if store.exists(&hash) {
                    checked_existing.insert(hash);
                    continue;
                }
                match payload.get("source") {
                    Some(source) if crate::tools::brush_source_is_replayable(self, source) => {
                        pending.push((hash, source.clone()));
                    }
                    _ => unreplayable += 1,
                }
            }
            (pending, unreplayable)
        };
        let mut replayed = 0usize;
        for (hash, source) in pending {
            match crate::tools::replay_brush_bitmap(self, doc_id, &source) {
                Ok(bytes) if yanshi_core::BlobHash::from_bytes(&bytes) == hash => {
                    store.put(&bytes)?;
                    replayed += 1;
                }
                _ => unreplayable += 1,
            }
        }
        Ok((replayed, unreplayable))
    }

    /// **把一份文档打成 `.yanshi` 工程包** ✓（真实用户提的缺口 ✓）。
    pub fn export_project(
        &mut self,
        doc_id: &str,
        include_bitmaps: bool,
        blob_bundle_mode: &str,
    ) -> Result<(Vec<u8>, ExportStats)> {
        if !matches!(blob_bundle_mode, "frontier" | "all_history") {
            return Err(crate::tools::err_detail!(InvalidArgument, "blob_bundle_mode 只接受 frontier（默认：完整原子日志 + 当前折叠必需的活跃 Blob）或 all_history（连同被新 Bake 或 Undo 遮蔽的历史 Blob 全量打包）"));
        }
        let dir = self.persist.as_ref().map(|persist| persist.doc_dir(doc_id));
        let _e3_t0 = std::time::Instant::now();
        let _e3 = |tag: &str| {
            if std::env::var_os("YANSHI_TRACE_EXPORT4").is_some() {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("/tmp/yanshi-export4-trace.log")
                    .and_then(|mut f| {
                        use std::io::Write;
                        writeln!(f, "EXPORT4 {tag} {} ms", _e3_t0.elapsed().as_millis())
                    });
            }
        };
        _e3("start");
        let atoms_text = match &dir {
            Some(dir) => std::fs::read_to_string(dir.join("atoms.jsonl")).map_err(|error| {
                crate::tools::err_detail!(
                    ReferenceNotFound,
                    format!("读不到原子日志 {doc_id}: {error}")
                )
            })?,
            None => self.in_memory_atoms_jsonl(doc_id)?,
        };
        _e3("read_atoms");
        let mut wanted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut tile_wanted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut refs_by_blob: std::collections::BTreeMap<String, Vec<serde_json::Value>> =
            std::collections::BTreeMap::new();
        let mut broken_lines = 0usize;
        for line in atoms_text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<serde_json::Value>(line) {
                Ok(atom) => {
                    let mut atom_blobs: Vec<&str> = Vec::new();
                    if let Some(blobs) = atom
                        .get("refs")
                        .and_then(|refs| refs.get("blobs"))
                        .and_then(serde_json::Value::as_array)
                    {
                        atom_blobs.extend(blobs.iter().filter_map(serde_json::Value::as_str));
                    }
                    if let Some(blobs) = atom
                        .get("payload")
                        .and_then(|payload| payload.get("refs"))
                        .and_then(|refs| refs.get("blobs"))
                        .and_then(serde_json::Value::as_array)
                    {
                        atom_blobs.extend(blobs.iter().filter_map(serde_json::Value::as_str));
                    }
                    if let Some(subset) = atom
                        .get("payload")
                        .and_then(|payload| payload.get("text_provenance"))
                        .and_then(|prov| prov.get("subset_blob"))
                        .and_then(serde_json::Value::as_str)
                    {
                        atom_blobs.push(subset);
                    }
                    if !atom_blobs.is_empty() {
                        atom_blobs.sort_unstable();
                        atom_blobs.dedup();
                        let minimal_payload = atom
                            .get("payload")
                            .and_then(serde_json::Value::as_object)
                            .map(|map| {
                                let mut out = serde_json::Map::new();
                                for key in [
                                    "source",
                                    "bitmap",
                                    "replayable",
                                    "medium",
                                    "text_provenance",
                                ] {
                                    if let Some(v) = map.get(key) {
                                        out.insert(key.to_owned(), v.clone());
                                    }
                                }
                                if let Some(data_source) = map
                                    .get("data")
                                    .and_then(serde_json::Value::as_object)
                                    .and_then(|data| data.get("source"))
                                {
                                    let mut data_out = serde_json::Map::new();
                                    data_out.insert("source".to_owned(), data_source.clone());
                                    out.insert(
                                        "data".to_owned(),
                                        serde_json::Value::Object(data_out),
                                    );
                                }
                                serde_json::Value::Object(out)
                            })
                            .unwrap_or(serde_json::Value::Null);
                        for hash in atom_blobs {
                            wanted.insert(hash.to_owned());
                            refs_by_blob
                                .entry(hash.to_owned())
                                .or_default()
                                .push(minimal_payload.clone());
                        }
                    }
                    if let Some(tiles) = atom
                        .get("payload")
                        .and_then(|payload| payload.get("tiles"))
                        .and_then(serde_json::Value::as_str)
                    {
                        tile_wanted.insert(tiles.to_owned());
                    }
                }
                Err(_) => broken_lines += 1,
            }
        }
        _e3("parse_and_collect");
        let mut frontier_omitted_historical_blobs = 0usize;
        if blob_bundle_mode == "frontier" {
            let mut all_bake_hashes: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            let mut all_atoms: Vec<yanshi_core::Atom> = Vec::new();
            for line in atoms_text.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(atom) = serde_json::from_str::<yanshi_core::Atom>(line) {
                    if yanshi_core::bake::is_bake_kind(atom.kind) {
                        if atom.kind == yanshi_core::AtomKind::BakeLayer {
                            if let Some(hash) =
                                atom.payload.get("blob_hash").and_then(|v| v.as_str())
                            {
                                all_bake_hashes.insert(hash.to_owned());
                            }
                        } else {
                            for (_, _, hash, _) in yanshi_core::bake::bake_document_entries(&atom) {
                                all_bake_hashes.insert(hash);
                            }
                        }
                    }
                    all_atoms.push(atom);
                } else if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                    let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if kind == "bake_layer" {
                        if let Some(hash) = value
                            .get("payload")
                            .and_then(|payload| payload.get("blob_hash"))
                            .and_then(|v| v.as_str())
                        {
                            all_bake_hashes.insert(hash.to_owned());
                        }
                    } else if kind == "bake_document" {
                        if let Some(layers) = value
                            .get("payload")
                            .and_then(|payload| payload.get("layers"))
                            .and_then(|v| v.as_array())
                        {
                            for entry in layers {
                                if let Some(hash) = entry.get("blob_hash").and_then(|v| v.as_str())
                                {
                                    all_bake_hashes.insert(hash.to_owned());
                                }
                            }
                        }
                    }
                }
            }
            let suppressed = yanshi_core::fold::compute_suppressed(&all_atoms);
            let mut effective_bake_hashes: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            {
                let mut latest: std::collections::BTreeMap<String, (u64, String)> =
                    std::collections::BTreeMap::new();
                for atom in &all_atoms {
                    if !yanshi_core::bake::is_bake_kind(atom.kind) || suppressed.contains(&atom.id)
                    {
                        continue;
                    }
                    if atom.kind == yanshi_core::AtomKind::BakeDocument {
                        for (layer_id, _, hash, _) in yanshi_core::bake::bake_document_entries(atom)
                        {
                            let entry = latest.entry(layer_id).or_insert((0, String::new()));
                            if atom.seq >= entry.0 {
                                *entry = (atom.seq, hash);
                            }
                        }
                        continue;
                    }
                    let Some(layer_id) = atom.payload.get("layer_id").and_then(|v| v.as_str())
                    else {
                        continue;
                    };
                    let Some(hash) = atom.payload.get("blob_hash").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let entry = latest
                        .entry(layer_id.to_owned())
                        .or_insert((0, String::new()));
                    if atom.seq >= entry.0 {
                        *entry = (atom.seq, hash.to_owned());
                    }
                }
                for (_, (_, hash)) in latest {
                    effective_bake_hashes.insert(hash);
                }
            }
            let mut live_hashes: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            if let Some(document) = self.document(doc_id) {
                for object in document.state().objects.values() {
                    for blob in &object.blobs {
                        live_hashes.insert(blob.to_string());
                    }
                    if let Some(hash) = object.data.get("blob_hash").and_then(|v| v.as_str()) {
                        live_hashes.insert(hash.to_owned());
                    }
                }
            }
            let mut omitted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for hash in &all_bake_hashes {
                if !effective_bake_hashes.contains(hash) && !live_hashes.contains(hash) {
                    omitted.insert(hash.clone());
                }
            }
            for hash in &omitted {
                if wanted.remove(hash) {
                    frontier_omitted_historical_blobs += 1;
                }
            }
        }
        let mut entries = vec![crate::archive::TarEntry {
            path: "atoms.jsonl".to_owned(),
            bytes: atoms_text.into_bytes(),
        }];
        let meta_bytes = match &dir {
            Some(dir) => std::fs::read(dir.join("meta.json")).ok(),
            None => self.in_memory_meta_json(doc_id),
        };
        if let Some(meta) = meta_bytes {
            entries.push(crate::archive::TarEntry {
                path: "meta.json".to_owned(),
                bytes: meta,
            });
        }
        let head = self.document_mut(doc_id)?.head_seq();
        entries.push(crate::archive::TarEntry {
            path: "render.seq".to_owned(),
            bytes: head.to_string().into_bytes(),
        });
        entries.push(crate::archive::TarEntry {
            path: "blobs.encoding".to_owned(),
            bytes: PACKAGE_BLOB_ENCODING.as_bytes().to_vec(),
        });
        let store = self.store();
        let mut blob_count = 0usize;
        let mut plain_bytes = 0usize;
        let mut packed_bytes = 0usize;
        let mut omitted = 0usize;
        let mut kept_no_recipe = 0usize;
        let mut kept_no_recipe_reasons: std::collections::BTreeMap<&'static str, usize> =
            Default::default();
        let mut kept_mismatch = 0usize;
        let mut kept_missing = 0usize;
        let mut missing: Vec<String> = Vec::new();
        let mut missing_body = 0usize;
        let mut missing_derived = 0usize;
        let mut derived_not_packaged = 0usize;
        let mut missing_hashes: Vec<String> = Vec::new();
        _e3("pack_headers");
        for hash_text in &wanted {
            let hash: yanshi_core::BlobHash = hash_text.parse().map_err(|_| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("日志里有一个不合法的 blob 引用：{hash_text}")
                )
            })?;
            if !include_bitmaps {
                let all_replayable = refs_by_blob.get(hash_text).is_some_and(|payloads| {
                    !payloads.is_empty()
                        && payloads.iter().all(|payload| {
                            crate::tools::payload_brush_source(payload).is_some_and(|source| {
                                crate::tools::brush_source_is_replayable(self, source)
                            })
                        })
                });
                if all_replayable {
                    let source = refs_by_blob[hash_text]
                        .iter()
                        .find_map(crate::tools::payload_brush_source)
                        .cloned()
                        .unwrap_or(Value::Null);
                    let proof_key = export_proof_key(self, &source, &hash);
                    if let Some(key) = &proof_key {
                        if export_proof_lookup(key) {
                            omitted += 1;
                            continue;
                        }
                    }
                    let reproved = crate::tools::replay_brush_bitmap(self, doc_id, &source);
                    if let Ok(replayed) = reproved {
                        if yanshi_core::BlobHash::from_bytes(&replayed) == hash {
                            if let Some(key) = &proof_key {
                                export_proof_remember(key);
                            }
                            omitted += 1;
                            continue;
                        }
                    }
                    kept_mismatch += 1;
                } else {
                    kept_no_recipe += 1;
                    *kept_no_recipe_reasons
                        .entry(crate::tools::payloads_replay_rejection(
                            self,
                            refs_by_blob.get(hash_text),
                        ))
                        .or_insert(0) += 1;
                }
            }
            let bytes = match store.get(&hash) {
                Ok(bytes) => bytes,
                Err(error) => {
                    kept_missing += 1;
                    missing_body += 1;
                    missing_hashes.push(hash_text.clone());
                    missing.push(format!(
                        "位图 {hash} 在存储里不存在 ⇒ 这一条**没有**装进包: {}",
                        error
                            .context
                            .detail
                            .clone()
                            .unwrap_or_else(|| "（无细节）".to_owned())
                    ));
                    continue;
                }
            };
            let hex = hash.hex();
            let packed = yanshi_render::png::zlib_compress_best(&bytes);
            plain_bytes += bytes.len();
            packed_bytes += packed.len();
            entries.push(crate::archive::TarEntry {
                path: format!("blobs/sha256/{}/{}/{}", &hex[0..2], &hex[2..4], hex),
                bytes: packed,
            });
            blob_count += 1;
        }
        for hash_text in &tile_wanted {
            if wanted.contains(hash_text) {
                continue;
            }
            derived_not_packaged += 1;
            let hash: yanshi_core::BlobHash = hash_text.parse().map_err(|_| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("日志里有一个不合法的 tile 引用：{hash_text}")
                )
            })?;
            if !store.exists(&hash) {
                missing_derived += 1;
            }
        }
        if missing_body > 0 {
            return Err(crate::tools::err_detail!(ReferenceNotFound, format!("工程包缺本体 blob ⇒ 无法导出（missing_body={missing_body}，missing_derived={missing_derived}）⇒ 补齐被引用的本体 blob 再导出；只缺派生 tile 时仍可导出" )));
        }
        let missing_lines = missing_hashes
            .iter()
            .map(|hash| format!("missing_blobs: {hash}\n"))
            .collect::<String>();
        let reasons_line = kept_no_recipe_reasons
            .iter()
            .map(|(reason, n)| format!("{reason}={n}"))
            .collect::<Vec<_>>()
            .join("|");
        entries.push(crate::archive::TarEntry {
            path: "BUILD-INFO".to_owned(),
            bytes: format!(
                "name: yanshi\ndoc_id: {doc_id}\nhead_seq: {head}\nblobs: {blob_count}\n\
                 blobs_omitted_replayable: {omitted}\n\
                 include_bitmaps: {include_bitmaps}\n\
                 blob_bundle_mode: {blob_bundle_mode}\n\
                 frontier_omitted_historical_blobs: {frontier_omitted_historical_blobs}\n\
                 {missing_lines}\
                 blobs_kept_no_replayable_recipe: {kept_no_recipe}\n\
                 blobs_kept_no_replayable_recipe_reasons: {reasons_line}\n\
                 blobs_kept_replay_mismatch: {kept_mismatch}\n\
                 blob_encoding: {PACKAGE_BLOB_ENCODING}\n\
                 blob_bytes_plain: {plain_bytes}\nblob_bytes_packed: {packed_bytes}\n\
                 unparsable_atom_lines: {broken_lines}\n\
                 restore: 把本包解开到 <root>/ 之下即可（atoms.jsonl 是唯一权威，仅 import 重放可恢复省掉的位图，直接读 blob 的消费方仍见缺失）\n"
            )
            .into_bytes(),
        });
        entries.push(crate::archive::TarEntry {
            path: "README.txt".to_owned(),
            bytes: b"Yanshi project package.\n\
Contents:\n  atoms.jsonl      append-only atom log; this is the authority\n\
  meta.json        document metadata\n  render.seq       the seq that render corresponds to\n\
  blobs.encoding   how blobs/ is encoded (zlib = byte-exact deflate of the raw blob)\n\
  blobs/           content-addressed blobs referenced by the log\n\
Not every blob is here: a patch whose brush recipe provably replays byte-exact is omitted\n\
(BUILD-INFO blobs_omitted_replayable). Importing replays those from the log; blobs whose\n\
pixels cannot be proven reproducible (canvas-reading brushes, media strokes) are always kept.\n\
Boundary (default packages are NOT byte-self-contained): only the import path restores\n\
an omitted bitmap. A consumer that unpacks blobs/ directly without import replay still\n\
sees the omitted bitmaps as missing. Judge a package with verify_package (complete=true\n\
means import-replayable); do not judge self-containment from the export receipt's\n\
missing_body, which is a storage-side count (0 on every successful export). Counts in\n\
omitted/missing_body/missing_derived are deduplicated blob hashes, not stroke counts.\n\
Restore under <root>/ of a yanshi-serve instance (the doc lives under docs/<doc_id>/):\n\
  mkdir -p <root>/docs/<doc_id>\n\
  mv atoms.jsonl meta.json <root>/docs/<doc_id>/\n\
  mv blobs <root>/            # merge into the workspace CAS; same encoding it already uses\n\
The first open replays any omitted bitmap into the local CAS; later opens just read it.\n"
                .to_vec(),
        });
        Ok((
            crate::archive::write_tar(&entries),
            ExportStats {
                blob_count,
                blob_bytes_plain: plain_bytes,
                blob_bytes_packed: packed_bytes,
                omitted,
                kept_no_recipe,
                kept_no_recipe_reasons,
                kept_mismatch,
                kept_missing,
                missing,
                missing_body,
                missing_derived,
                derived_not_packaged,
                frontier_omitted_historical_blobs,
            },
        ))
    }

    /// **把一张"整幅"PNG 存成渲染缓存** ✓（`render.png` + `render.seq` ✓，"打开即图片" 14.5 ✓）。
    pub(super) fn in_memory_atoms_jsonl(&self, doc_id: &str) -> Result<String> {
        let document = self.documents.get(doc_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"))
        })?;
        let head = document.log().head_seq();
        let mut text = String::new();
        for seq in 1..=head {
            match document.log().by_seq(seq) {
                Some(atom) => {
                    let line = serde_json::to_string(atom).map_err(|error| {
                        crate::tools::err_detail!(
                            InvalidArgument,
                            format!("原子序列化失败: {error}")
                        )
                    })?;
                    text.push_str(&line);
                    text.push('\n');
                }
                None => eprintln!("⚠ 内存导出：文档 {doc_id} 的日志里没有 seq {seq} ⇒ 跳过这一条"),
            }
        }
        Ok(text)
    }

    /// **纯内存工作区现造 `meta.json`** ✓（F2；缺 meta 会被导入端读成 0×0 ✗）。
    pub(super) fn in_memory_meta_json(&self, doc_id: &str) -> Option<Vec<u8>> {
        let document = self.documents.get(doc_id)?;
        let meta = DocumentMeta {
            doc_id: doc_id.to_owned(),
            width: document.state().width,
            height: document.state().height,
            created_at: document.created_at(),
            tokens: Vec::new(),
            tokens_hashed: true,
        };
        serde_json::to_vec(&meta).ok()
    }
}
