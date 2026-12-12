//! Lensfun 镜头数据库（设计 5.9.1／5.9.4，第四包）：**只用数据、自写

use std::path::Path;

/// 一条 PTLens / poly3 畸变标定（文件原样）。
#[derive(Debug, Clone, PartialEq)]
pub struct DistortionEntry {
    pub focal: f32,
    /// 模型名字面（"ptlens" / "poly3" / …）；非 ptlens 的条目保留在
    pub model: String,
    pub a: f32,
    pub b: f32,
    pub c: f32,
}

/// 一条 TCA 标定（linear：只有 vr/vb；poly3：另有 br/bb）。
#[derive(Debug, Clone, PartialEq)]
pub struct TcaEntry {
    pub focal: f32,
    pub model: String,
    pub vr: f32,
    pub vb: f32,
    pub br: f32,
    pub bb: f32,
}

/// 一条暗角标定（pa 模型：k1/k2/k3 在某个 (焦距, 光圈, 距离) 档上）。
#[derive(Debug, Clone, PartialEq)]
pub struct VignettingEntry {
    pub focal: f32,
    pub aperture: f32,
    pub distance: f32,
    pub model: String,
    pub k1: f32,
    pub k2: f32,
    pub k3: f32,
}

/// 一支镜头的全部标定数据（库原样，未插值）。
#[derive(Debug, Clone, PartialEq)]
pub struct LensEntry {
    pub maker: String,
    /// 主型号名（无 lang 属性的 `<model>`；与 EXIF 匹配的主口径）。
    pub model: String,
    /// 其余语言/别名型号（带 lang 的 `<model>`），匹配时一并认。
    pub aliases: Vec<String>,
    pub mount: Option<String>,
    /// 标定画幅的裁切系数 C_cal（画幅换算用，设计 5.9.3）。
    pub cropfactor: Option<f32>,
    /// `<center>` 光心偏移：本阶段不消费（设计 5.9 定版忽略并留痕），
    pub center: Option<[f32; 2]>,
    pub distortion: Vec<DistortionEntry>,
    pub tca: Vec<TcaEntry>,
    pub vignetting: Vec<VignettingEntry>,
}

impl LensEntry {
    /// 记录里的镜头标识：`maker + model`（与 EXIF 镜头显示名同口径）。
    pub fn lens_id(&self) -> String {
        if self.model.starts_with(&self.maker) {
            self.model.clone()
        } else {
            format!("{} {}", self.maker, self.model)
        }
    }
}

/// 一份装好的镜头库：条目 + 出处 + 版本（全部要进 applied 留痕）。
#[derive(Debug, Clone, PartialEq)]
pub struct LensDb {
    /// 出处标识（"bundled-subset" / 外挂目录路径口径 "external:<name>"）。
    pub source: String,
    /// 数据库版本字面（Lensfun 的 db timestamp 或子集标注）。
    pub version: String,
    pub lenses: Vec<LensEntry>,
    /// 装载时跳过的坏条目数（留痕用，不静默）。
    pub skipped_entries: usize,
}

/// 名称归一化（匹配专用）：小写 + 只留字母数字。EXIF 的
pub fn normalize_name(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 在库中匹配镜头（设计 5.9.4 定版顺序）：
pub fn find_lens<'a>(
    db: &'a LensDb,
    make: Option<&str>,
    model: Option<&str>,
) -> Option<(&'a LensEntry, &'static str)> {
    let model = model?.trim();
    if model.is_empty() {
        return None;
    }
    let want_model = normalize_name(model);
    let want_full = match make {
        Some(m) if !m.trim().is_empty() => normalize_name(&format!("{} {}", m, model)),
        _ => String::new(),
    };
    let names_of = |entry: &LensEntry| -> Vec<String> {
        let mut names = vec![normalize_name(&entry.model)];
        names.extend(entry.aliases.iter().map(|a| normalize_name(a)));
        names
    };
    for entry in &db.lenses {
        let id = normalize_name(&entry.lens_id());
        if (!want_full.is_empty() && id == want_full) || id == want_model {
            return Some((entry, "exact"));
        }
        if names_of(entry).iter().any(|n| n == &want_model) {
            return Some((entry, "exact"));
        }
    }
    let mut candidates: Vec<&LensEntry> = Vec::new();
    for entry in &db.lenses {
        let id = normalize_name(&entry.lens_id());
        let hit = names_of(entry)
            .iter()
            .any(|n| n.contains(&want_model) || want_model.contains(n.as_str()))
            || id.contains(&want_model)
            || (!want_model.is_empty() && want_model.contains(&id));
        if hit {
            candidates.push(entry);
        }
    }
    if candidates.len() == 1 {
        return Some((candidates[0], "contains"));
    }
    None
}

/// 按名字面在库中找镜头（lens_override 的手动路径）：把调用方给的
pub fn find_lens_by_name<'a>(db: &'a LensDb, name: &str) -> Option<(&'a LensEntry, &'static str)> {
    if let Some(found) = find_lens(db, None, Some(name)) {
        return Some(found);
    }
    let (first, rest) = name.trim().split_once(char::is_whitespace)?;
    find_lens(db, Some(first), Some(rest))
}

fn unescape_xml(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix('#')
                .and_then(|n| {
                    if let Some(hex) = n.strip_prefix('x') {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        n.parse::<u32>().ok()
                    }
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let mut search = tag;
    loop {
        let pos = search.find(key)?;
        let after = &search[pos + key.len()..];
        let after = after.trim_start();
        if let Some(after) = after.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next()?;
            if quote == '"' || quote == '\'' {
                let inner = &after[1..];
                let end = inner.find(quote)?;
                return Some(&inner[..end]);
            }
            return None;
        }
        search = &search[pos + 1..];
        let _ = search;
    }
}

fn attr_f32(tag: &str, key: &str) -> Option<f32> {
    attr(tag, key).and_then(|v| v.trim().parse::<f32>().ok())
}

fn element_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let after_open = &xml[start..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    Some(unescape_xml(body[..end].trim()))
}

/// 解析一份 Lensfun 格式 XML 文本为条目列表。返回 (条目, 跳过数)：
pub fn parse_lensfun_xml(xml: &str) -> (Vec<LensEntry>, usize) {
    let mut lenses = Vec::new();
    let mut skipped = 0usize;
    let mut rest = xml;
    while let Some(start) = rest.find("<lens>") {
        let after = &rest[start + "<lens>".len()..];
        let Some(end) = after.find("</lens>") else {
            break;
        };
        let block = &after[..end];
        rest = &after[end + "</lens>".len()..];
        match parse_lens_block(block) {
            Some(entry) => lenses.push(entry),
            None => skipped += 1,
        }
    }
    (lenses, skipped)
}

fn parse_lens_block(block: &str) -> Option<LensEntry> {
    let maker = element_text(block, "maker")?;
    let mut model: Option<String> = None;
    let mut aliases: Vec<String> = Vec::new();
    let mut scan = block;
    while let Some(pos) = scan.find("<model") {
        let tail = &scan[pos..];
        let Some(gt) = tail.find('>') else { break };
        let open_tag = &tail[..gt];
        let body = &tail[gt + 1..];
        let Some(close) = body.find("</model>") else {
            break;
        };
        let text = unescape_xml(body[..close].trim());
        if attr(open_tag, "lang").is_none() && model.is_none() {
            model = Some(text);
        } else if !text.is_empty() {
            aliases.push(text);
        }
        scan = &body[close + "</model>".len()..];
    }
    let model = model?;
    let mut entry = LensEntry {
        maker,
        model,
        aliases,
        mount: element_text(block, "mount"),
        cropfactor: element_text(block, "cropfactor").and_then(|v| v.trim().parse::<f32>().ok()),
        center: None,
        distortion: Vec::new(),
        tca: Vec::new(),
        vignetting: Vec::new(),
    };
    if let Some(pos) = block.find("<center") {
        let tail = &block[pos..];
        if let Some(gt) = tail.find('>') {
            let tag = &tail[..gt];
            if let (Some(x), Some(y)) = (attr_f32(tag, "x"), attr_f32(tag, "y")) {
                entry.center = Some([x, y]);
            }
        }
    }
    for (tag, _) in [("distortion", 0), ("tca", 0), ("vignetting", 0)] {
        let mut scan = block;
        let needle = format!("<{tag}");
        while let Some(pos) = scan.find(&needle) {
            let tail = &scan[pos..];
            let Some(gt) = tail.find('>') else { break };
            let open_tag = &tail[..gt];
            match tag {
                "distortion" => {
                    if let (Some(focal), Some(model_name)) =
                        (attr_f32(open_tag, "focal"), attr(open_tag, "model"))
                    {
                        entry.distortion.push(DistortionEntry {
                            focal,
                            model: model_name.to_string(),
                            a: attr_f32(open_tag, "a").unwrap_or(0.0),
                            b: attr_f32(open_tag, "b").unwrap_or(0.0),
                            c: attr_f32(open_tag, "c").unwrap_or(0.0),
                        });
                    }
                }
                "tca" => {
                    if let (Some(focal), Some(model_name)) =
                        (attr_f32(open_tag, "focal"), attr(open_tag, "model"))
                    {
                        entry.tca.push(TcaEntry {
                            focal,
                            model: model_name.to_string(),
                            vr: attr_f32(open_tag, "vr").unwrap_or(1.0),
                            vb: attr_f32(open_tag, "vb").unwrap_or(1.0),
                            br: attr_f32(open_tag, "br").unwrap_or(0.0),
                            bb: attr_f32(open_tag, "bb").unwrap_or(0.0),
                        });
                    }
                }
                "vignetting" => {
                    if let (Some(focal), Some(model_name)) =
                        (attr_f32(open_tag, "focal"), attr(open_tag, "model"))
                    {
                        entry.vignetting.push(VignettingEntry {
                            focal,
                            aperture: attr_f32(open_tag, "aperture").unwrap_or(0.0),
                            distance: attr_f32(open_tag, "distance").unwrap_or(0.0),
                            model: model_name.to_string(),
                            k1: attr_f32(open_tag, "k1").unwrap_or(0.0),
                            k2: attr_f32(open_tag, "k2").unwrap_or(0.0),
                            k3: attr_f32(open_tag, "k3").unwrap_or(0.0),
                        });
                    }
                }
                _ => unreachable!(),
            }
            scan = &tail[gt + 1..];
        }
    }
    Some(entry)
}

/// 打包子集 XML（从 Lensfun 数据库摘录的常用镜头，出处/授权见
pub const BUNDLED_SUBSET_XML: &str = include_str!("../data/lensfun-subset.xml");

/// 打包子集的版本字面（与摘录时上游 db timestamp 对应，见 ATTRIBUTION）。
pub const BUNDLED_SUBSET_VERSION: &str = "lensfun-subset@1577948414";

/// 只装打包子集（进程内缓存已解析结果，避免每次 RAW 导入重复解析 94 KiB 内置 XML）。
pub fn bundled_db() -> LensDb {
    static BUNDLED: std::sync::OnceLock<LensDb> = std::sync::OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            let (lenses, skipped) = parse_lensfun_xml(BUNDLED_SUBSET_XML);
            LensDb {
                source: "bundled-subset".to_string(),
                version: BUNDLED_SUBSET_VERSION.to_string(),
                lenses,
                skipped_entries: skipped,
            }
        })
        .clone()
}

/// 从目录装外挂库：读全部 `*.xml`（文件名排序，装载确定性），
pub fn load_db_dir(dir: &Path) -> std::io::Result<LensDb> {
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "xml") {
            files.push(path);
        }
    }
    files.sort();
    let mut lenses = Vec::new();
    let mut skipped = 0usize;
    for file in &files {
        let text = std::fs::read_to_string(file)?;
        let (mut parsed, bad) = parse_lensfun_xml(&text);
        lenses.append(&mut parsed);
        skipped += bad;
    }
    let version = std::fs::read_to_string(dir.join("timestamp.txt"))
        .map(|t| format!("lensfun@{}", t.trim()))
        .unwrap_or_else(|_| "lensfun@unknown".to_string());
    Ok(LensDb {
        source: format!("external:{}", dir.display()),
        version,
        lenses,
        skipped_entries: skipped,
    })
}

/// 合并两份库：`over` 中与 `base` 同 ID（maker+model 归一化全等）的
pub fn merge_db(base: LensDb, over: LensDb) -> LensDb {
    let mut lenses = base.lenses;
    let mut index_by_id: std::collections::HashMap<String, usize> =
        std::collections::HashMap::with_capacity(lenses.len() + over.lenses.len());
    for (idx, entry) in lenses.iter().enumerate() {
        index_by_id
            .entry(normalize_name(&entry.lens_id()))
            .or_insert(idx);
    }
    for entry in over.lenses {
        let id = normalize_name(&entry.lens_id());
        if let Some(&slot) = index_by_id.get(&id) {
            lenses[slot] = entry;
        } else {
            let slot = lenses.len();
            lenses.push(entry);
            index_by_id.insert(id, slot);
        }
    }
    LensDb {
        source: over.source,
        version: over.version,
        lenses,
        skipped_entries: base.skipped_entries + over.skipped_entries,
    }
}

/// 本进程的生效库：打包子集保底；环境变量 `YANSHI_LENSFUN_DIR`
pub fn default_db() -> (LensDb, Vec<String>) {
    let mut notes = Vec::new();
    let base = bundled_db();
    if let Ok(dir) = std::env::var("YANSHI_LENSFUN_DIR") {
        if !dir.trim().is_empty() {
            match load_db_dir(Path::new(&dir)) {
                Ok(external) => {
                    notes.push(format!(
                        "镜头库：已合并外挂目录 {dir}（{} 支镜头，同 ID 覆盖打包子集）",
                        external.lenses.len()
                    ));
                    return (merge_db(base, external), notes);
                }
                Err(error) => {
                    notes.push(format!(
                        "镜头库：外挂目录 {dir} 装载失败（{error}），已退回打包子集"
                    ));
                }
            }
        }
    }
    (base, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<lensdatabase version="2">
    <lens>
        <maker>FixtureOptics</maker>
        <model>FixtureOptics Zoom 18-135mm f/3.5-5.6</model>
        <model lang="en">FixtureOptics Zoom 18-135mm f/3.5-5.6</model>
        <mount>Fixture Mount</mount>
        <cropfactor>1.6</cropfactor>
        <center x="0.01" y="-0.02"/>
        <calibration>
            <distortion model="ptlens" focal="18" a="0.03" b="-0.1" c="0.05"/>
            <distortion model="ptlens" focal="35" a="0.01" b="-0.02" c="0.01"/>
            <tca model="poly3" focal="18" vr="1.001" vb="0.999" br="0.0001" bb="-0.0001"/>
            <vignetting model="pa" focal="18" aperture="3.5" distance="0.5" k1="-0.4" k2="0.1" k3="-0.02"/>
        </calibration>
    </lens>
    <lens>
        <model>缺厂商的坏条目</model>
    </lens>
</lensdatabase>"#;

    #[test]
    fn parses_real_lensfun_shape_and_counts_bad_entries() {
        let (lenses, skipped) = parse_lensfun_xml(FIXTURE);
        assert_eq!(lenses.len(), 1);
        assert_eq!(skipped, 1);
        let lens = &lenses[0];
        assert_eq!(lens.maker, "FixtureOptics");
        assert_eq!(lens.cropfactor, Some(1.6));
        assert_eq!(lens.center, Some([0.01, -0.02]));
        assert_eq!(lens.distortion.len(), 2);
        assert_eq!(lens.distortion[0].a, 0.03);
        assert_eq!(lens.tca[0].model, "poly3");
        assert_eq!(lens.vignetting[0].distance, 0.5);
    }

    #[test]
    fn matching_exact_contains_and_ambiguous() {
        let (lenses, _) = parse_lensfun_xml(FIXTURE);
        let db = LensDb {
            source: "test".into(),
            version: "v".into(),
            lenses,
            skipped_entries: 0,
        };
        let (_, via) = find_lens(&db, None, Some("Zoom18-135mm f/3.5-5.6")).unwrap();
        assert_eq!(via, "contains");
        let (_, via) = find_lens(
            &db,
            Some("FixtureOptics"),
            Some("FixtureOptics Zoom 18-135mm f/3.5-5.6"),
        )
        .unwrap();
        assert_eq!(via, "exact");
        assert!(find_lens(&db, None, Some("不存在的镜头 50mm")).is_none());
    }

    #[test]
    fn bundled_subset_covers_v5_lenses_and_rejects_unknown_sigma() {
        let db = bundled_db();
        assert_eq!(db.version, BUNDLED_SUBSET_VERSION);
        assert_eq!(db.skipped_entries, 0);
        assert!(db.lenses.len() >= 12);
        let added = [
            "Nikkor Z 24-70mm f/4 S",
            "Nikkor Z 24-120mm f/4 S",
            "XF23mmF2 R WR",
            "Ricoh GR III & compatibles + GW-4",
            "Olympus M.Zuiko Digital ED 14-42mm f/3.5-5.6 EZ",
            "Lumix G Vario 14-140mm f/3.5-5.6",
        ];
        for name in added {
            let (entry, _) = find_lens(&db, None, Some(name))
                .unwrap_or_else(|| panic!("bundled subset 缺少镜头：{name}"));
            let items = entry.distortion.len() + entry.tca.len() + entry.vignetting.len();
            assert!(items > 0, "镜头 {name} 无标定条目");
        }
        let (ez, _) = find_lens(
            &db,
            Some("Olympus"),
            Some("M.Zuiko Digital ED 14-42mm F3.5-5.6 EZ"),
        )
        .unwrap();
        assert!(!ez.distortion.is_empty());
        assert!(ez.tca.is_empty() && ez.vignetting.is_empty());
        let (_, via) = find_lens(&db, Some("Nikon"), Some("Nikkor Z 24-70mm f/4 S")).unwrap();
        assert_eq!(via, "exact");
        let (_, via) = find_lens(
            &db,
            Some("Olympus"),
            Some("M.Zuiko Digital ED 14-42mm F3.5-5.6 EZ"),
        )
        .unwrap();
        assert_eq!(via, "exact");
        let (_, via) = find_lens(
            &db,
            Some("Lumix"),
            Some("G Vario 14-140mm F3.5-5.6 Asph. Power OIS"),
        )
        .unwrap();
        assert_eq!(via, "contains");
        assert!(find_lens(
            &db,
            Some("Sigma"),
            Some("APO 170-500mm F5-6.3 Aspherical RF")
        )
        .is_none());
    }
}
