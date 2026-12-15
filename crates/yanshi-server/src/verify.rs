//! **服务端工程包体检 `verify_package`**（期 2 块 3，D2）。

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;
use yanshi_core::Result;

/// 一条引用在日志里某次出现时的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RefClass {
    /// 内容本体：位图 / 蒙版 / 补丁（缺了 ⇒ 画面真的少一块）。
    Body,
    /// 派生：tile 分块索引（缺了 ⇒ 由本体重建，仍可重放）。
    Derived,
    /// 未知上下文（既不含 `tiles` 也不含本体子串）。
    Other,
}

/// 引用类别的**最终裁决**：本体胜出；未知 ⇒ 本体（fail-safe）。
pub fn resolve_class(classes: &BTreeSet<RefClass>) -> RefClass {
    if classes.contains(&RefClass::Body) {
        RefClass::Body
    } else if classes.contains(&RefClass::Derived) {
        RefClass::Derived
    } else {
        RefClass::Body
    }
}

/// **按值扫 64 位十六进制哈希**（与 `check_package.py` 的 `HEX64` 同口径）。
pub fn scan_hex64(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        if !bytes[start].is_ascii_hexdigit() || bytes[start].is_ascii_uppercase() {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < bytes.len()
            && bytes[end].is_ascii_hexdigit()
            && !bytes[end].is_ascii_uppercase()
        {
            end += 1;
        }
        if end - start == 64 {
            out.insert(text[start..end].to_owned());
        }
        start = end;
    }
    out
}

/// **一个 JSON 字符串值是不是 blob 引用**：去 `sha256:` 前缀后恰好 64 位小写十六进制。
pub fn hash_from_str(raw: &str) -> Option<String> {
    let stripped = raw.strip_prefix("sha256:").unwrap_or(raw);
    if stripped.len() == 64
        && stripped
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Some(stripped.to_owned())
    } else {
        None
    }
}

fn classify_path(path: &str) -> RefClass {
    let lowered = path.to_lowercase();
    if lowered.contains("tiles") {
        RefClass::Derived
    } else if lowered.contains("bitmap")
        || lowered.contains("refs")
        || lowered.contains("mask")
        || lowered.contains("patch")
    {
        RefClass::Body
    } else {
        RefClass::Other
    }
}

/// **递归扫一个 JSON 值**，把每个 blob 引用的出现类别记进 `out`。
pub fn collect_classes(value: &Value, path: &str, out: &mut BTreeMap<String, BTreeSet<RefClass>>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                collect_classes(child, &format!("{path}.{key}"), out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_classes(item, &format!("{path}[]"), out);
            }
        }
        Value::String(text) => {
            if let Some(hash) = hash_from_str(text) {
                out.entry(hash).or_default().insert(classify_path(path));
            }
        }
        _ => {}
    }
}

/// **给一条内存里的原子做分类**（`export_png` 的缺本体检查用，与日志行同一口径）。
pub fn collect_atom_classes(
    payload: &Value,
    refs_blobs: &[String],
    out: &mut BTreeMap<String, BTreeSet<RefClass>>,
) {
    collect_classes(payload, "payload", out);
    for blob in refs_blobs {
        if let Some(hash) = hash_from_str(blob) {
            out.entry(hash).or_default().insert(RefClass::Body);
        }
    }
}

/// **包里 `BUILD-INFO` 的机读部分**（导出端写，见 `service.rs`）。
#[derive(Debug, Default, Clone)]
pub struct BuildInfo {
    /// 导出时 `include_bitmaps` 的取值（老包没有这一行 ⇒ `None`）。
    pub include_bitmaps: Option<bool>,
    /// `blobs_omitted_replayable` 的记数（老包没有这一行 ⇒ `None`）。
    pub omitted_declared: Option<usize>,
    /// 导出时存储里就没有的本体 blob（`missing_blobs: <hash>`，每缺一个一行）。
    pub missing_declared: BTreeSet<String>,
}

/// 解析 `BUILD-INFO` 文本里的机读行（不认识的行直接跳过）。
pub fn parse_build_info(text: &str) -> BuildInfo {
    let mut info = BuildInfo::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("include_bitmaps:") {
            info.include_bitmaps = match rest.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
        } else if let Some(rest) = line.strip_prefix("blobs_omitted_replayable:") {
            info.omitted_declared = rest.trim().parse::<usize>().ok();
        } else if let Some(rest) = line.strip_prefix("missing_blobs:") {
            if let Some(hash) = hash_from_str(rest.trim()) {
                info.missing_declared.insert(hash);
            }
        }
    }
    info
}

/// **一次包体检的报告**（`verify_package` 的回执本体，可直接序列化）。
#[derive(Debug, Clone, Serialize)]
pub struct PackageReport {
    /// 日志里引用的不同 blob 数（文本口径：`atoms.jsonl` 原文扫 64 位十六进制）。
    pub referenced: usize,
    /// 包里 `blobs/` 下的 blob 数（含没被任何原子引用的孤儿）。
    pub present: usize,
    /// 既被引用、包里也有的 blob 数。
    pub present_and_referenced: usize,
    /// 真缺的总数（`== missing_body + missing_derived`，不含 `omitted`）。
    pub missing_total: usize,
    /// 缺的本体 blob 数。
    pub missing_body: usize,
    /// 缺的派生 tile 数。
    pub missing_derived: usize,
    /// 有意省掉的可重放位图数（不是缺失，不进 `missing_total`）。
    pub omitted: usize,
    /// `BUILD-INFO` 记的省掉数（老包没有这一行 ⇒ `None`）。
    pub omitted_declared: Option<usize>,
    /// 解析失败的原子行数（它们的哈希按本体 fail-safe 计入 `missing_body`）。
    pub unparsable_lines: usize,
    /// **包是否完整**：`missing_body == 0`（只缺派生 ⇒ 完整，可重放）。
    pub complete: bool,
    /// 缺的本体哈希（排序后，`sha256:` 前缀已去掉）。
    pub missing_body_hashes: Vec<String>,
    /// 缺的派生哈希（排序后）。
    pub missing_derived_hashes: Vec<String>,
    /// 省掉的可重放位图哈希（排序后）。
    pub omitted_hashes: Vec<String>,
    /// 人读的判定说明（机读字段在上面；这里只解释，不承载判定）。
    pub warnings: Vec<String>,
    /// 包内原子日志的 live 笔数（与 `get_stroke_log` 的 `total` 同口径：
    pub stroke_count: usize,
    /// 匹配为笔触、但因最近一次动作是 `revert` 而被排除的笔数。
    pub stroke_reverted_excluded: usize,
}

fn atom_is_stroke(atom: &Value) -> bool {
    let payload = atom.get("payload").unwrap_or(&Value::Null);
    if let Some(source) = payload.get("source").filter(|value| value.is_object()) {
        return matches!(
            source.get("kind").and_then(Value::as_str),
            Some("brush") | Some("medium") | Some("draw")
        );
    }
    if !matches!(
        atom.get("kind").and_then(Value::as_str),
        Some("draw_stroke") | Some("erase")
    ) {
        return false;
    }
    payload.get("data").is_some_and(Value::is_object)
}

/// **数包内原子日志的 live 笔数**，返回 `(stroke_count, stroke_reverted_excluded)`。
pub fn count_live_strokes(atoms_text: &str) -> (usize, usize) {
    let atoms: Vec<Value> = atoms_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect();
    let mut last_action: BTreeMap<String, bool> = BTreeMap::new();
    for atom in &atoms {
        if !matches!(
            atom.get("kind").and_then(Value::as_str),
            Some("revert") | Some("reapply")
        ) {
            continue;
        }
        if let Some(target) = atom
            .get("payload")
            .and_then(|payload| payload.get("target"))
            .and_then(Value::as_str)
        {
            last_action.insert(
                target.to_owned(),
                atom.get("kind").and_then(Value::as_str) == Some("revert"),
            );
        }
    }
    let reverted: BTreeSet<String> = last_action
        .iter()
        .filter(|(_, is_revert)| **is_revert)
        .map(|(id, _)| id.clone())
        .collect();
    let mut stroke_count = 0usize;
    let mut stroke_reverted_excluded = 0usize;
    for atom in &atoms {
        if !atom_is_stroke(atom) {
            continue;
        }
        if atom
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| reverted.contains(id))
        {
            stroke_reverted_excluded += 1;
        } else {
            stroke_count += 1;
        }
    }
    (stroke_count, stroke_reverted_excluded)
}

/// **体检一个 `.yanshi` 包的字节**（`verify_package` 的实现本体）。
pub fn verify_package_bytes(
    bytes: &[u8],
    is_replayable: &dyn Fn(&Value) -> bool,
) -> Result<PackageReport> {
    crate::file_source::check_size(
        "工程包",
        bytes.len(),
        crate::file_source::max_upload_bytes(),
    )?;
    let entries = crate::archive::read_tar(bytes)?;
    let atoms_entry = entries.iter().find(|entry| entry.path == "atoms.jsonl");
    let Some(atoms_entry) = atoms_entry else {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "包里根本没有 atoms.jsonl ⇒ 这不是一个可重放的工程包".to_owned()
        ));
    };
    let atoms_text = String::from_utf8_lossy(&atoms_entry.bytes).into_owned();
    let referenced = scan_hex64(&atoms_text);
    let mut present = BTreeSet::new();
    for entry in &entries {
        let parts: Vec<&str> = entry.path.split('/').collect();
        if parts.first() == Some(&"blobs") {
            if let Some(last) = parts.last() {
                if last.len() == 64 {
                    present.insert(last.to_string());
                }
            }
        }
    }
    let build_info = entries
        .iter()
        .find(|entry| entry.path == "BUILD-INFO")
        .map(|entry| parse_build_info(&String::from_utf8_lossy(&entry.bytes)))
        .unwrap_or_default();
    let mut classes: BTreeMap<String, BTreeSet<RefClass>> = BTreeMap::new();
    let mut payloads_by_hash: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut unparsable_lines = 0usize;
    for line in atoms_text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(atom) = serde_json::from_str::<Value>(line) else {
            unparsable_lines += 1;
            continue;
        };
        let mut here: BTreeMap<String, BTreeSet<RefClass>> = BTreeMap::new();
        collect_classes(&atom, "", &mut here);
        let payload = atom.get("payload").cloned().unwrap_or(Value::Null);
        for (hash, kinds) in here {
            classes.entry(hash.clone()).or_default().extend(kinds);
            payloads_by_hash
                .entry(hash)
                .or_default()
                .push(payload.clone());
        }
    }
    let present_and_referenced = referenced.intersection(&present).count();
    let missing: BTreeSet<String> = referenced.difference(&present).cloned().collect();
    let mut missing_body_hashes: Vec<String> = Vec::new();
    let mut missing_derived_hashes: Vec<String> = Vec::new();
    let mut omitted_hashes: Vec<String> = Vec::new();
    for hash in &missing {
        let class = classes
            .get(hash)
            .map(resolve_class)
            .unwrap_or(RefClass::Body);
        match class {
            RefClass::Derived => missing_derived_hashes.push(hash.clone()),
            RefClass::Body | RefClass::Other => {
                if build_info.missing_declared.contains(hash) {
                    missing_body_hashes.push(hash.clone());
                } else if build_info.include_bitmaps == Some(false) {
                    let payloads = payloads_by_hash.get(hash);
                    let replayable = payloads
                        .is_some_and(|list| !list.is_empty() && list.iter().all(is_replayable));
                    if replayable {
                        omitted_hashes.push(hash.clone());
                    } else {
                        missing_body_hashes.push(hash.clone());
                    }
                } else {
                    missing_body_hashes.push(hash.clone());
                }
            }
        }
    }
    let missing_body = missing_body_hashes.len();
    let missing_derived = missing_derived_hashes.len();
    let omitted = omitted_hashes.len();
    let mut warnings: Vec<String> = Vec::new();
    if missing_body > 0 {
        warnings.push(format!(
            "缺本体 {missing_body} 个（首个 {}）⇒ 那些笔触会渲染成空白，先补 blob 再谈重放",
            missing_body_hashes[0]
        ));
    }
    if missing_derived > 0 {
        warnings.push(format!(
            "只缺派生 tile {missing_derived} 个，本体全在 ⇒ 实测能重放（tile 由本体重建），但不要拿它主张离线无损归档"
        ));
    }
    if omitted > 0 {
        warnings.push(format!(
            "另有 {omitted} 个位图是导出时有意省掉的可重放位图（omitted），不在缺失里"
        ));
    }
    if unparsable_lines > 0 {
        warnings.push(format!(
            "原子日志里有 {unparsable_lines} 行解析失败，它们的引用按本体 fail-safe 计入 missing_body"
        ));
    }
    let (stroke_count, stroke_reverted_excluded) = count_live_strokes(&atoms_text);
    Ok(PackageReport {
        referenced: referenced.len(),
        present: present.len(),
        present_and_referenced,
        missing_total: missing_body + missing_derived,
        missing_body,
        missing_derived,
        omitted,
        omitted_declared: build_info.omitted_declared,
        unparsable_lines,
        complete: missing_body == 0,
        missing_body_hashes,
        missing_derived_hashes,
        omitted_hashes,
        warnings,
        stroke_count,
        stroke_reverted_excluded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// **64 位跑的边界**：恰好 64 算、65 不算、带 `sha256:` 前缀的照算。
    #[test]
    fn hex_scan_counts_only_exact_64_runs() {
        let hash = "a".repeat(64);
        let long = "b".repeat(65);
        let text = format!("x {hash} y sha256:{hash} z {long} w");
        let found = scan_hex64(&text);
        assert_eq!(found.len(), 1, "65 位的段一个都不该算：{found:?}");
        assert!(found.contains(&hash), "恰好 64 位的段应当算：{found:?}");
    }

    /// **分类器与 `check_package.py` 同口径**：`tiles` ⇒ 派生，
    #[test]
    fn classifier_matches_the_python_rule() {
        let tile = "c".repeat(64);
        let body = "d".repeat(64);
        let both = "e".repeat(64);
        let unknown = "f".repeat(64);
        let atom = json!({
            "payload": {
                "tiles": tile,
                "bitmap": {"blob_hash": format!("sha256:{body}")},
                "other": {"deep": {"tiles": both, "bitmap": {"blob_hash": format!("sha256:{both}")}}},
                "mystery": unknown,
            },
            "refs": {"blobs": [format!("sha256:{body}")]}
        });
        let mut out = BTreeMap::new();
        collect_classes(&atom, "", &mut out);
        assert_eq!(
            resolve_class(&out[&tile]),
            RefClass::Derived,
            "只在 tiles 下出现 ⇒ 派生"
        );
        assert_eq!(
            resolve_class(&out[&body]),
            RefClass::Body,
            "bitmap + refs.blobs ⇒ 本体"
        );
        assert_eq!(
            resolve_class(&out[&both]),
            RefClass::Body,
            "同一哈希两处出现 ⇒ 本体胜出"
        );
        assert_eq!(
            resolve_class(out.get(&unknown).unwrap_or(&BTreeSet::new())),
            RefClass::Body,
            "未知上下文 ⇒ 本体 fail-safe"
        );
    }

    /// **`BUILD-INFO` 机读行**：三行都认，不认识的行跳过。
    #[test]
    fn build_info_parses_the_machine_lines() {
        let hash = "a".repeat(64);
        let info = parse_build_info(&format!(
            "name: yanshi\ninclude_bitmaps: false\nblobs_omitted_replayable: 2\nmissing_blobs: {hash}\nrestore: xxx\n"
        ));
        assert_eq!(info.include_bitmaps, Some(false));
        assert_eq!(info.omitted_declared, Some(2));
        assert!(info.missing_declared.contains(&hash));
    }

    /// **第 4 轮第 3 期口径簇的回调口径**（与 `write_verify_package` 的回调同款，
    fn r3_replayable(payload: &Value) -> bool {
        let origin_drawn = match payload.get("origin").and_then(Value::as_str) {
            Some(origin) => origin == "drawn",
            None => payload
                .get("source")
                .and_then(|source| source.get("brush"))
                .and_then(Value::as_str)
                .is_some(),
        };
        origin_drawn
            && payload
                .get("source")
                .and_then(|source| source.get("kind"))
                .and_then(Value::as_str)
                == Some("brush")
    }

    /// **包络 kind 不作判定依据 + 去重计数**：3 笔笔触共享同一本体哈希、
    fn brush_atom(hash: &str, origin: Option<&str>) -> Value {
        let mut payload = json!({
            "source": {"kind": "brush", "brush": "2B_pencil.myb", "points": [[0, 0, 0.5]]},
            "bitmap": {"blob_hash": format!("sha256:{hash}"), "size": 10, "mime_type": "image/x-yanshi-raw"},
        });
        if let Some(origin) = origin {
            payload["origin"] = json!(origin);
        }
        json!({"kind": "import_image", "payload": payload})
    }

    fn pack(atoms: &[Value], build_info: &str) -> Vec<u8> {
        let lines: Vec<String> = atoms
            .iter()
            .map(|atom| serde_json::to_string(atom).unwrap())
            .collect();
        crate::archive::write_tar(&[
            crate::archive::TarEntry {
                path: "atoms.jsonl".to_owned(),
                bytes: lines.join("\n").into_bytes(),
            },
            crate::archive::TarEntry {
                path: "BUILD-INFO".to_owned(),
                bytes: build_info.as_bytes().to_vec(),
            },
        ])
    }

    #[test]
    fn shared_brush_hash_counts_once_as_omitted() {
        let hash = "a".repeat(64);
        let atoms = vec![
            brush_atom(&hash, Some("drawn")),
            brush_atom(&hash, Some("drawn")),
            brush_atom(&hash, Some("drawn")),
        ];
        let report =
            verify_package_bytes(&pack(&atoms, "include_bitmaps: false\n"), &r3_replayable)
                .expect("包应当验得出来");
        assert_eq!(
            report.omitted, 1,
            "3 笔共享 1 哈希 ⇒ omitted 计 1，不是 3：{report:?}"
        );
        assert_eq!(report.missing_body, 0, "{report:?}");
        assert!(report.complete, "{report:?}");
        assert_eq!(report.omitted_hashes, vec![hash], "{report:?}");
    }

    /// **origin 门**：同一哈希被 3 笔引用，其中 1 笔 `origin == "imported"` ⇒
    #[test]
    fn imported_origin_blocks_omitted() {
        let hash = "b".repeat(64);
        let atoms = vec![
            brush_atom(&hash, Some("drawn")),
            brush_atom(&hash, Some("drawn")),
            brush_atom(&hash, Some("imported")),
        ];
        let report =
            verify_package_bytes(&pack(&atoms, "include_bitmaps: false\n"), &r3_replayable)
                .expect("包应当验得出来");
        assert_eq!(report.missing_body, 1, "{report:?}");
        assert_eq!(report.omitted, 0, "{report:?}");
        assert!(!report.complete, "{report:?}");
    }

    /// **照片真缺**：`import_image` 工具导入的用户照片（无 `source`、无生成参数、
    #[test]
    fn photo_body_loss_is_missing_not_omitted() {
        let hash = "c".repeat(64);
        let atom = json!({
            "kind": "import_image",
            "payload": {
                "origin": "imported",
                "bitmap": {"blob_hash": format!("sha256:{hash}"), "size": 10, "mime_type": "image/x-yanshi-raw"},
            },
        });
        let report =
            verify_package_bytes(&pack(&[atom], "include_bitmaps: false\n"), &r3_replayable)
                .expect("包应当验得出来");
        assert_eq!(report.missing_body, 1, "{report:?}");
        assert_eq!(report.omitted, 0, "{report:?}");
        assert!(!report.complete, "{report:?}");
    }

    /// **live 笔数口径**：`brush`/`medium`/`draw` 配方笔 + 矢量 `draw_stroke`
    #[test]
    fn live_stroke_count_matches_get_stroke_log_matching() {
        let text = [
            json!({"id": "s1", "kind": "import_image", "payload": {"source": {"kind": "brush", "brush": "2B_pencil.myb"}}}),
            json!({"id": "s2", "kind": "draw_stroke", "payload": {"data": {"points": [[0.0, 0.0]]}}}),
            json!({"id": "s3", "kind": "draw_stroke", "payload": {"source": {"kind": "medium"}}}),
            json!({"id": "f1", "kind": "fill", "payload": {"data": {"points": [[0.0, 0.0]]}}}),
            json!({"id": "h1", "kind": "draw_shape", "payload": {"data": {"points": [[0.0, 0.0]]}}}),
            json!({"id": "i1", "kind": "import_image", "payload": {"bitmap": {"blob_hash": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}),
            json!({"id": "x1", "kind": "import_image", "payload": {"source": {"kind": "texture"}}}),
        ]
        .iter()
        .map(|value| serde_json::to_string(value).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
            + "\n{not json\n";
        let (live, excluded) = count_live_strokes(&text);
        assert_eq!(live, 3, "s1/s2/s3 三笔都该算");
        assert_eq!(excluded, 0, "无撤销时排除数必须为 0");
    }

    /// **撤销口径与恒等式**：`revert` 掉一笔 ⇒ live −1、排除 +1、和不变；
    #[test]
    fn live_stroke_count_excludes_reverted_and_reapply_restores() {
        let base = [
            json!({"id": "s1", "kind": "import_image", "payload": {"source": {"kind": "brush"}}}),
            json!({"id": "s2", "kind": "draw_stroke", "payload": {"data": {"points": [[0.0, 0.0]]}}}),
            json!({"id": "c1", "kind": "create_layer", "payload": {}}),
        ];
        let mut lines: Vec<String> = base
            .iter()
            .map(|v| serde_json::to_string(v).unwrap())
            .collect();
        let (live, excluded) = count_live_strokes(&lines.join("\n"));
        assert_eq!((live, excluded), (2, 0));
        lines.push(
            serde_json::to_string(
                &json!({"id": "r1", "kind": "revert", "payload": {"target": "s1"}}),
            )
            .unwrap(),
        );
        let (live, excluded) = count_live_strokes(&lines.join("\n"));
        assert_eq!((live, excluded), (1, 1), "撤掉 s1 ⇒ live 1、排除 1");
        assert_eq!(
            live + excluded,
            2,
            "恒等式：live + 排除 == 全部匹配笔触原子数"
        );
        lines.push(
            serde_json::to_string(
                &json!({"id": "r2", "kind": "revert", "payload": {"target": "c1"}}),
            )
            .unwrap(),
        );
        let (live, excluded) = count_live_strokes(&lines.join("\n"));
        assert_eq!((live, excluded), (1, 1), "撤非笔触原子不影响两栏");
        lines.push(
            serde_json::to_string(
                &json!({"id": "r3", "kind": "reapply", "payload": {"target": "s1"}}),
            )
            .unwrap(),
        );
        let (live, excluded) = count_live_strokes(&lines.join("\n"));
        assert_eq!((live, excluded), (2, 0), "reapply 后 s1 回到 live");
    }
}
