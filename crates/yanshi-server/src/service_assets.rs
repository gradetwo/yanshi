//! 资产目录解析、色板/纹理读取与工作区资产管理（由 `service.rs` 拆分）。

use super::*;

/// **把资产目录解析成一个真实存在的路径** ✓（真实用户报告 ✓）。
pub fn resolve_assets_dir(
    configured: Option<std::path::PathBuf>,
    explicit: bool,
) -> (Option<std::path::PathBuf>, String) {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = configured.clone() {
        candidates.push(dir);
    }
    if !explicit {
        if let Ok(env_dir) = std::env::var("YANSHI_ASSETS_DIR") {
            if !env_dir.is_empty() {
                candidates.push(std::path::PathBuf::from(env_dir));
            }
        }
        candidates.push(std::path::PathBuf::from("../../assets"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            candidates.push(bin_dir.join("../share/yanshi"));
            candidates.push(bin_dir.join("assets"));
            candidates.push(bin_dir.join("../../assets"));
            for ancestor in bin_dir.ancestors().skip(3).take(6) {
                candidates.push(ancestor.join("assets"));
            }
        }
    }
    if explicit {
        if let Some(dir) = configured.clone() {
            if dir.exists() && !dir.join("textures").is_dir() && !dir.join("brushes").is_dir() {
                return (
                    None,
                    format!(
                        "显式资产目录 {} 已存在、但其下没有 brushes/ 或 textures/ 子目录 \
                         （期望结构：<资产目录>/brushes/ 或 <资产目录>/textures/），\
                         不再静默回退到默认候选，以免用上另一份资产",
                        dir.display()
                    ),
                );
            }
        }
    }
    for candidate in &candidates {
        if candidate.join("textures").is_dir() || candidate.join("brushes").is_dir() {
            let note = format!("资产目录：{}", candidate.display());
            return (Some(candidate.clone()), note);
        }
    }
    let tried = candidates
        .iter()
        .map(|candidate| candidate.display().to_string())
        .collect::<Vec<_>>()
        .join(" / ");
    (None, format!("资产目录：未找到（找过：{tried}）"))
}

/// **调色板里的一个颜色** ✓。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteColor {
    /// 红 ✓。
    pub r: u8,
    /// 绿 ✓。
    pub g: u8,
    /// 蓝 ✓。
    pub b: u8,
    /// 名字 ✓（`.gpl` 的第四列 ✓ / `open-color.json` 的键 ✓）—— 取不到就 `None` ✓。
    pub name: Option<String>,
}

/// **一条可用纹理** ✓（内置的或缓存的 ✓）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureEntry {
    /// 文件名 ✓（含扩展名 ✓）。
    pub name: String,
    /// 字节数 ✓。
    pub bytes: u64,
    /// **来源** ✓：`bundled` = 随发行包发布 ✓；`cache` = 抓到工作区里的 ✓。
    pub source: &'static str,
    /// **这个文件到底能不能用** ✓ —— **由内核判定** ✗，不是调用方看扩展名猜的 ✓。
    pub usable: bool,
}

pub(super) fn parse_gimp_palette(text: &str) -> Vec<PaletteColor> {
    let mut colors = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("GIMP Palette") {
            continue;
        }
        if trimmed.starts_with("Name:") || trimmed.starts_with("Columns:") {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(r), Some(g), Some(b)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(r), Ok(g), Ok(b)) = (r.parse::<u16>(), g.parse::<u16>(), b.parse::<u16>()) else {
            continue;
        };
        if r > 255 || g > 255 || b > 255 {
            continue;
        }
        let name = parts.collect::<Vec<_>>().join(" ");
        colors.push(PaletteColor {
            r: r as u8,
            g: g as u8,
            b: b as u8,
            name: if name.is_empty() { None } else { Some(name) },
        });
    }
    colors
}

pub(super) fn parse_open_color_json(text: &str) -> Result<Vec<PaletteColor>> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
        crate::tools::err_detail!(InvalidArgument, format!("不是合法 JSON：{error}"))
    })?;
    let object = value.as_object().ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            "JSON 调色板的最外层应当是对象：键是颜色名，值是十六进制色号，或是一串色号"
        )
    })?;
    let mut colors = Vec::new();
    for (key, entry) in object {
        match entry {
            serde_json::Value::String(hex) => {
                if let Some((r, g, b)) = parse_hex_color(hex) {
                    colors.push(PaletteColor {
                        r,
                        g,
                        b,
                        name: Some(key.clone()),
                    });
                }
            }
            serde_json::Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let Some(hex) = item.as_str() else { continue };
                    if let Some((r, g, b)) = parse_hex_color(hex) {
                        colors.push(PaletteColor {
                            r,
                            g,
                            b,
                            name: Some(format!("{key} {}", index + 1)),
                        });
                    }
                }
            }
            _ => continue,
        }
    }
    Ok(colors)
}

pub(super) fn parse_hex_color(text: &str) -> Option<(u8, u8, u8)> {
    let digits = text.trim().trim_start_matches('#');
    let parse = |slice: &str| u8::from_str_radix(slice, 16).ok();
    match digits.len() {
        3 => {
            let mut chars = digits.chars();
            let (r, g, b) = (chars.next()?, chars.next()?, chars.next()?);
            let expand = |c: char| u8::from_str_radix(&format!("{c}{c}"), 16).ok();
            Some((expand(r)?, expand(g)?, expand(b)?))
        }
        6 => Some((
            parse(&digits[0..2])?,
            parse(&digits[2..4])?,
            parse(&digits[4..6])?,
        )),
        _ => None,
    }
}

pub(super) fn asset_layout(kind: &str) -> Result<(&'static str, &'static [&'static str])> {
    Ok(match kind {
        "brush" => ("brushes", &["myb"] as &[&str]),
        "texture" => ("textures", &["png"] as &[&str]),
        "palette" => ("palettes", &["json", "kpl", "gpl", "txt"] as &[&str]),
        other => {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("未知资产种类 {other} ⇒ 可用：brush / texture / palette")
            ))
        }
    })
}

pub(super) fn asset_file_usable(kind: &str, path: &std::path::Path, extension: &str) -> bool {
    match kind {
        "texture" => extension == "png" && png_is_decodable(path),
        "brush" => extension == "myb",
        "palette" => match extension {
            "gpl" | "kpl" => file_starts_with(path, b"GIMP Palette"),
            "json" => {
                let head = read_head(path, 8);
                let trimmed = head
                    .iter()
                    .copied()
                    .skip_while(|byte| byte.is_ascii_whitespace())
                    .collect::<Vec<u8>>();
                matches!(trimmed.first(), Some(b'{') | Some(b'['))
            }
            _ => false,
        },
        _ => false,
    }
}

pub(super) fn read_head(path: &std::path::Path, limit: usize) -> Vec<u8> {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buffer = vec![0u8; limit];
    match file.read(&mut buffer) {
        Ok(read) => {
            buffer.truncate(read);
            buffer
        }
        Err(_) => Vec::new(),
    }
}

pub(super) fn file_starts_with(path: &std::path::Path, prefix: &[u8]) -> bool {
    let head = read_head(path, prefix.len().max(16));
    head.starts_with(prefix)
}

pub(super) fn png_is_decodable(path: &std::path::Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 33];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    if &header[0..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR" {
        return false;
    }
    let depth = header[24];
    let color = header[25];
    let interlace = header[28];
    depth == 8 && interlace == 0 && (color == 2 || color == 6)
}

pub(super) fn asset_file_name(name: &str) -> Result<String> {
    let clean = name.trim();
    if clean.is_empty()
        || clean.starts_with('.')
        || clean.contains('/')
        || clean.contains('\\')
        || clean.contains("..")
    {
        crate::tools::bail_invalid!("资产文件名不合法：{name}");
    }
    Ok(clean.to_string())
}

pub(super) fn read_texture_dir(path: &std::path::Path) -> Result<Vec<(String, u64)>> {
    let mut found: Vec<(String, u64)> = Vec::new();
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(error) => {
            return Err(crate::tools::err_detail!(
                ReferenceNotFound,
                format!("读不到纹理目录 {}：{error}", path.display())
            ));
        }
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        found.push((file_name, meta.len()));
    }
    found.sort();
    Ok(found)
}

impl Workspace {
    /// **纹理缓存目录** ✓（`<root>/textures` ✓ —— **不入 git** ✗）。
    pub fn texture_cache_dir(&self, dir: Option<&str>) -> Result<std::path::PathBuf> {
        let Some(persist) = self.persist.as_ref() else {
            return Err(crate::tools::err_detail!(
                PreconditionFailed,
                "纹理缓存需要落盘工作区（启动时给 --root）⇒ 纯内存模式没有地方放它们"
            ));
        };
        let name = dir.unwrap_or("textures");
        if name.is_empty() || name.contains("..") || name.starts_with('/') || name.contains('\\') {
            crate::tools::bail_invalid!("纹理缓存目录名不合法：{name}");
        }
        Ok(persist.root().join(name))
    }

    /// **指定随发行包发布的资产根目录** ✓（仓库里是 `assets/` ✓；包内是 `share/yanshi` ✓）。
    pub fn with_assets_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.assets_dir = dir;
        self
    }

    /// **列出某类资产** ✓（`kind` ∈ `brush` / `texture` / `palette` ✓）。
    pub fn list_assets(&self, kind: &str) -> Result<Vec<TextureEntry>> {
        let (sub, extensions) = asset_layout(kind)?;
        let mut found: Vec<TextureEntry> = Vec::new();
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let cache = self.asset_dir(kind).ok();
        let bundled = self.assets_dir.as_ref().map(|root| root.join(sub));
        for (path, source) in [(cache, "cache"), (bundled, "bundled")] {
            let Some(path) = path else { continue };
            for (name, bytes) in read_texture_dir(&path)?.into_iter() {
                if !seen.insert(name.clone()) {
                    continue;
                }
                let extension = name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .unwrap_or_default();
                if !extensions.contains(&extension.as_str()) {
                    continue;
                }
                let usable = asset_file_usable(kind, &path.join(&name), &extension);
                found.push(TextureEntry {
                    name,
                    bytes,
                    source,
                    usable,
                });
            }
        }
        found.sort_by(|a, b| (a.source, &a.name).cmp(&(b.source, &b.name)));
        Ok(found)
    }

    /// **纹理** ✓ = `list_assets("texture")` 的薄包装 ✓。
    pub fn list_textures(&self, _dir: Option<&str>) -> Result<Vec<TextureEntry>> {
        self.list_assets("texture")
    }

    /// **导入一件资产** ✓（笔刷 / 纹理 / 调色板 ✓）—— **MCP 与 Web 共用这一个入口** ✓。
    pub fn import_asset(
        &self,
        kind: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> Result<std::path::PathBuf> {
        if self.is_read_only() {
            return Err(crate::tools::err_detail!(
                PermissionDenied,
                format!("工作区处于只读模式（--read-only）⇒ 拒绝向磁盘写入资产 {name}")
            ));
        }
        let (sub, extensions) = asset_layout(kind)?;
        let clean = asset_file_name(name)?;
        let extension = clean
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        if !extensions.contains(&extension.as_str()) {
            crate::tools::bail_invalid!(
                "{kind} 不接受 .{extension} ⇒ 可用扩展名：{}",
                extensions.join(" / ")
            );
        }
        if bytes.is_empty() {
            crate::tools::bail_invalid!("{name} 是空文件 ⇒ 没有可导入的内容");
        }
        let dir = self.asset_dir(kind)?;
        std::fs::create_dir_all(&dir).map_err(|error| {
            crate::tools::err_detail!(
                PreconditionFailed,
                format!("建不了资产目录 {}：{error}", dir.display())
            )
        })?;
        let target = dir.join(&clean);
        if target.exists() && !overwrite {
            return Err(crate::tools::err_detail!(
                Conflict,
                format!(
                    "{} 已存在 ⇒ 想替换请传 overwrite: true（不会静默覆盖 ✓）",
                    target.display()
                )
            ));
        }
        std::fs::write(&target, bytes).map_err(|error| {
            crate::tools::err_detail!(
                PreconditionFailed,
                format!("写不进 {}：{error}", target.display())
            )
        })?;
        let _ = sub;
        Ok(target)
    }

    /// **把资产名解析成实际文件路径** ✓（**缓存优先、内置其次** ✓ —— 与列举时的优先级一致 ✓）。
    pub fn resolve_asset(&self, kind: &str, name: &str) -> Result<std::path::PathBuf> {
        let (sub, _) = asset_layout(kind)?;
        let clean = asset_file_name(name)?;
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(dir) = self.asset_dir(kind) {
            candidates.push(dir.join(&clean));
        }
        if let Some(root) = self.assets_dir.as_ref() {
            candidates.push(root.join(sub).join(&clean));
        }
        for candidate in &candidates {
            if candidate.is_file() {
                return Ok(candidate.clone());
            }
        }
        let available: Vec<String> = self
            .list_assets(kind)?
            .into_iter()
            .filter(|entry| entry.usable)
            .map(|entry| entry.name)
            .collect();
        let shown = if available.is_empty() {
            "（当前一个都没有）".to_string()
        } else {
            let mut head: Vec<String> = available.iter().take(8).cloned().collect();
            if available.len() > 8 {
                head.push(format!("…（共 {} 个）", available.len()));
            }
            head.join(" / ")
        };
        Err(crate::tools::err_detail!(
            ReferenceNotFound,
            format!("找不到 {kind} 「{clean}」⇒ 可用的有：{shown}")
        ))
    }

    /// **读一个调色板的颜色** ✓（`.gpl` / `.kpl` / `.json` ✓）—— **MCP 与 Web 共用这一个入口** ✓。
    pub fn palette_colors(&self, name: &str) -> Result<Vec<PaletteColor>> {
        let path = self.resolve_asset("palette", name)?;
        let text = std::fs::read_to_string(&path).map_err(|error| {
            crate::tools::err_detail!(
                ReferenceNotFound,
                format!("读不到调色板 {}：{error}", path.display())
            )
        })?;
        let extension = path
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let colors = match extension.as_str() {
            "gpl" | "kpl" => parse_gimp_palette(&text),
            "json" => parse_open_color_json(&text)?,
            other => {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    format!("还不支持解析 .{other} ⇒ 目前支持 gpl / kpl / json")
                ))
            }
        };
        if colors.is_empty() {
            return Err(crate::tools::err_detail!(
                PreconditionFailed,
                format!("{} 里没解析出任何颜色 ⇒ 多半不是这两种格式", path.display())
            ));
        }
        Ok(colors)
    }

    /// **某类资产的缓存目录** ✓（`<root>/<子目录>` ✓ —— 内置资产**不在这里** ✓）。
    pub fn asset_dir(&self, kind: &str) -> Result<std::path::PathBuf> {
        let (sub, _) = asset_layout(kind)?;
        let Some(persist) = self.persist.as_ref() else {
            return Err(crate::tools::err_detail!(
                PreconditionFailed,
                format!("{kind} 的导入需要落盘工作区（启动时给 --root）⇒ 纯内存模式没有地方放它")
            ));
        };
        Ok(persist.root().join(sub))
    }
}
