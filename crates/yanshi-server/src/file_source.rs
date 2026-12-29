//! **文件来源解析**（设计文档《RAW 导入支持：需求与详细设计》第 4 章的落地，单一来源）。

use std::io::Read;
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use yanshi_core::{ErrorCode, ErrorContext, Result, YanshiError};

/// 上传／拉取的体积上限缺省值（256MiB）——与 `yanshi-http` 的 `blob_upload` 同源。
pub const DEFAULT_MAX_UPLOAD_BYTES: usize = 256 * 1024 * 1024;

/// 全仓唯一的体积上限出处：环境变量 `YANSHI_MAX_UPLOAD_BYTES` 覆盖，缺省
pub fn max_upload_bytes() -> usize {
    std::env::var("YANSHI_MAX_UPLOAD_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_UPLOAD_BYTES)
}

/// URL 拉取的连接超时（设计 4.3 定版 10s，常量不许各处另写）。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// URL 拉取的总超时（设计 4.3 定版 30s，含读完响应体）。
pub const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// URL 拉取最多跟随的重定向跳数（设计 4.3 定版 5 跳）。
pub const MAX_REDIRECTS: u32 = 5;

/// 一条通道的种类（回显 `source` 字段用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// 本地文件路径。
    Path,
    /// http(s) URL 拉取。
    Url,
    /// 内嵌 base64 正文。
    Base64,
}

impl SourceKind {
    /// 回显用的字面量。
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::Path => "path",
            SourceKind::Url => "url",
            SourceKind::Base64 => "base64",
        }
    }
}

/// URL 拉取成功后的产物：字节 + 回显要用的事实（最终 URL、声明类型、magic 实测格式）。
#[derive(Debug)]
pub struct FetchedUrl {
    /// 响应体字节（已过体积上限校验）。
    pub bytes: Vec<u8>,
    /// 跟随重定向后的最终 URL。
    pub final_url: String,
    /// 响应声明的 `Content-Type`（原样，可能为 None）。
    pub content_type: Option<String>,
    /// magic bytes 实测到的格式（认不出为 None）。
    pub detected_format: Option<&'static str>,
    /// 声明类型与实测格式不一致（以实测为准，仅标注，不拒绝）。
    pub content_type_mismatch: bool,
}

/// `path` 参数是不是 http(s) URL 形态（设计 4.2：形态由前缀判定）。
pub fn is_http_url(text: &str) -> bool {
    text.starts_with("http://") || text.starts_with("https://")
}

/// 取 `scheme://` 里的 scheme（没有 `://` 时为 None）——用来拒绝 `file://` 等
pub fn url_scheme(text: &str) -> Option<&str> {
    let (scheme, _) = text.split_once("://")?;
    if !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        Some(scheme)
    } else {
        None
    }
}

/// 三来源互斥判定（设计 4.2 定版）：`given` 是本次实际给了的来源名
pub fn check_exclusive(given: &[&str]) -> Result<()> {
    if given.len() > 1 {
        crate::tools::bail_invalid!(
            "来源互斥：{} 只能给一个（本次给了 {} 个：{}）",
            given.join(" / "),
            given.len(),
            given.join("、"),
        );
    }
    Ok(())
}

/// 体积上限校验（设计 4.3/4.4）：超限 ⇒ `ResourceExhausted`，文案与 HTTP
pub fn check_size(what: &str, len: usize, cap: usize) -> Result<()> {
    if len > cap {
        return Err(crate::tools::err_detail!(
            ResourceExhausted,
            format!("{what} {len} 字节超过上限 {cap}")
        ));
    }
    Ok(())
}

/// 解析 `data_base64` 参数：纯 base64 正文（设计 4.2：不带 `data:` 前缀，
pub fn decode_base64_param(args: &Value, key: &str, cap: usize) -> Result<Option<Vec<u8>>> {
    let Some(text) = args.get(key).and_then(Value::as_str) else {
        return Ok(None);
    };
    if text.starts_with("data:") {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            format!("{key} 只收纯 base64 正文：请去掉开头的 `data:…;base64,` 前缀再传")
        ));
    }
    let bytes = crate::base64::decode(text).ok_or_else(|| {
        crate::tools::err_detail!(
            InvalidArgument,
            format!("{key} 不是合法 base64（标准字母表 + `=` 填充）")
        )
    })?;
    check_size(key, bytes.len(), cap)?;
    Ok(Some(bytes))
}

/// 本地路径解析（设计 4.4：沿用 `put_blob` 第 1230/1232 轮已落地的沙箱，
pub fn resolve_local_path(
    raw: &str,
    root: Option<&Path>,
    cap: usize,
) -> Result<(Vec<u8>, PathBuf)> {
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        crate::tools::bail_invalid!("path 不许含 `..` 组件（防路径穿越）：{raw}");
    }
    let candidate = match root {
        Some(root) if !Path::new(raw).is_absolute() => root.join(raw),
        _ => PathBuf::from(raw),
    };
    let resolved = std::fs::canonicalize(&candidate)
        .map_err(|e| crate::tools::err_detail!(InvalidArgument, format!("读不到 {raw}：{e}")))?;
    let canonical_root = root.and_then(|r| std::fs::canonicalize(r).ok());
    let inside_root = canonical_root
        .as_ref()
        .is_some_and(|r| resolved.starts_with(r));
    if inside_root {
        if let Some(r) = canonical_root.as_ref() {
            if let Ok(rel) = resolved.strip_prefix(r) {
                if let Some(first) = rel.components().next() {
                    let first_str = first.as_os_str().to_string_lossy();
                    if matches!(
                        first_str.as_ref(),
                        "docs" | "blobs" | "stash" | "preferences.json"
                    ) {
                        return Err(YanshiError::new(
                            ErrorCode::PermissionDenied,
                            ErrorContext::detail(format!(
                                "拒绝读取工作区内部存储路径 {raw}（docs/blobs/stash 不可作为导入源文件）"
                            )),
                        ));
                    }
                }
            }
        }
    }
    if !inside_root {
        match root {
            Some(_root) => {
                return Err(YanshiError::new(
                    ErrorCode::InvalidArgument,
                    ErrorContext::detail(format!(
                        "path 必须落在工作区根目录之内：收到 {raw}（把文件放到 --root 指定的目录之下再传）"
                    )),
                ));
            }
            None => {
                return Err(crate::tools::err_detail!(PreconditionFailed, format!("这个工作区没有根目录（以 `--root` 启动才有）⇒ 不接受 path 形态：{raw} ⇒ 改用 base64 传字节，或让服务端带 --root 启动" )));
            }
        }
    }
    let bytes = read_file_bounded(&resolved, raw, "文件", cap)?;
    Ok((bytes, resolved))
}

/// 带大小上限读取已规范化的本地文件（先看 metadata 再 take(cap + 1)，避免 OOM）。
pub fn read_file_bounded(resolved: &Path, raw: &str, what: &str, cap: usize) -> Result<Vec<u8>> {
    let meta = std::fs::metadata(resolved)
        .map_err(|e| crate::tools::err_detail!(InvalidArgument, format!("读不到 {raw}：{e}")))?;
    if meta.len() > cap as u64 {
        return Err(crate::tools::err_detail!(
            ResourceExhausted,
            format!("{what} {} 字节超过上限 {cap}", meta.len())
        ));
    }
    let file = std::fs::File::open(resolved)
        .map_err(|e| crate::tools::err_detail!(InvalidArgument, format!("读不到 {raw}：{e}")))?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(cap));
    file.take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| crate::tools::err_detail!(InvalidArgument, format!("读不到 {raw}：{e}")))?;
    check_size(what, bytes.len(), cap)?;
    Ok(bytes)
}

/// 工程包输入路径沙箱（供 `verify_package` / `import_project` 共用）：
/// 只允许位于工作区 `--root` 或导出目录（`YANSHI_EXPORT_DIR` / `<root>/exports` / `./exports`）
/// 内的文件（经 `canonicalize` 防符号链接逃逸），且强制 `cap` 字节上限。
/// 本地图片/参考图路径沙箱（供 `import_image` / `analyze_ink_structure` / `write_calligraphy` / `fit_delta_strokes` 共用）：
/// 禁止 `..` 路径穿越与非法 scheme，只允许位于工作区 `--root` 或导出目录（`export_root`）之内的文件（经 `canonicalize` 防符号链接逃逸），
/// 且强制 `cap` 字节上限防 OOM。
pub fn resolve_local_image_path(
    raw: &str,
    workspace_root: Option<&Path>,
    export_root: &Path,
    cap: usize,
) -> Result<(Vec<u8>, PathBuf)> {
    if raw.trim().is_empty() {
        return Err(crate::tools::err_detail!(InvalidArgument, "path 不能为空"));
    }
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        crate::tools::bail_invalid!("path 不许含 `..` 组件（防路径穿越）：{raw}");
    }
    if let Some(scheme) = url_scheme(raw) {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            format!("本地图片 path 只接受受限本地路径，不支持 {scheme}://")
        ));
    }
    let candidate = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else if let Some(root) = workspace_root {
        let in_root = root.join(raw);
        if in_root.exists() {
            in_root
        } else {
            export_root.join(raw)
        }
    } else {
        export_root.join(raw)
    };
    let resolved = std::fs::canonicalize(&candidate).map_err(|error| {
        crate::tools::err_detail!(InvalidArgument, format!("读不到本地图片 {raw}：{error}"))
    })?;
    let mut allowed_roots = Vec::new();
    if let Some(root) = workspace_root {
        if let Ok(canon) = std::fs::canonicalize(root) {
            allowed_roots.push(canon);
        }
    }
    if let Ok(canon) = std::fs::canonicalize(export_root) {
        allowed_roots.push(canon);
    }
    if let Ok(canon) = std::fs::canonicalize(std::env::temp_dir()) {
        allowed_roots.push(canon);
    }
    let inside = allowed_roots
        .iter()
        .any(|allowed| resolved.starts_with(allowed));
    if !inside {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            format!("拒绝读取 {raw}：本地图片必须位于工作区根目录（--root）、导出目录或系统临时目录之内")
        ));
    }
    let bytes = read_file_bounded(&resolved, raw, "本地图片", cap)?;
    Ok((bytes, resolved))
}

/// 工程包输入路径沙箱（供 `verify_package` / `import_project` 共用）：
/// 只允许位于工作区 `--root` 或导出目录（`YANSHI_EXPORT_DIR` / `<root>/exports` / `./exports`）
/// 内的文件（经 `canonicalize` 防符号链接逃逸），且强制 `cap` 字节上限。
pub fn resolve_package_path(
    raw: &str,
    workspace_root: Option<&Path>,
    export_root: &Path,
    cap: usize,
) -> Result<(Vec<u8>, PathBuf)> {
    if raw.trim().is_empty() {
        return Err(crate::tools::err_detail!(InvalidArgument, "path 不能为空"));
    }
    if let Some(scheme) = url_scheme(raw) {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            format!("工程包 path 只接受本地受限路径，不支持 {scheme}://")
        ));
    }
    let candidate = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else if let Some(root) = workspace_root {
        let in_root = root.join(raw);
        if in_root.exists() {
            in_root
        } else {
            export_root.join(raw)
        }
    } else {
        export_root.join(raw)
    };
    let resolved = std::fs::canonicalize(&candidate).map_err(|error| {
        crate::tools::err_detail!(ReferenceNotFound, format!("读不到工程包 {raw}：{error}"))
    })?;
    let mut allowed_roots = Vec::new();
    if let Some(root) = workspace_root {
        if let Ok(canon) = std::fs::canonicalize(root) {
            allowed_roots.push(canon);
        }
    }
    if let Ok(canon) = std::fs::canonicalize(export_root) {
        allowed_roots.push(canon);
    }
    let inside = allowed_roots
        .iter()
        .any(|allowed| resolved.starts_with(allowed));
    if !inside {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            format!("拒绝读取 {raw}：工程包必须位于工作区根目录（--root）或导出目录之内")
        ));
    }
    let bytes = read_file_bounded(&resolved, raw, "工程包", cap)?;
    Ok((bytes, resolved))
}

/// magic bytes 认格式（设计 4.3 的复核口径）：只认入库链真能消费的签名，
pub fn detect_format(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        b if b.starts_with(b"\x89PNG\r\n\x1a\n") => Some("png"),
        b if b.starts_with(b"\xff\xd8\xff") => Some("jpeg"),
        b if b.starts_with(b"GIF8") => Some("gif"),
        b if b.starts_with(b"BM") => Some("bmp"),
        b if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" => Some("webp"),
        b if b.starts_with(b"II*\x00") || b.starts_with(b"MM\x00*") => Some("tiff"),
        b if b.starts_with(b"8BPS") => Some("psd"),
        _ => None,
    }
}

fn content_type_mismatch(content_type: Option<&str>, detected: Option<&str>) -> bool {
    let Some(ct) = content_type else {
        return false;
    };
    let ct = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let Some(detected) = detected else {
        return false;
    };
    let declared = match ct.as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpeg"),
        "image/gif" => Some("gif"),
        "image/bmp" | "image/x-ms-bmp" => Some("bmp"),
        "image/webp" => Some("webp"),
        "image/tiff" => Some("tiff"),
        "image/vnd.adobe.photoshop" => Some("psd"),
        _ => None,
    };
    matches!(declared, Some(d) if d != detected)
}

fn resolve_location(current: &str, location: &str) -> Option<String> {
    if is_http_url(location) {
        return Some(location.to_owned());
    }
    let (scheme, rest) = current.split_once("://")?;
    let (authority, _path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if let Some(stripped) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{stripped}"));
    }
    if location.starts_with('/') {
        return Some(format!("{scheme}://{authority}{location}"));
    }
    let base_dir = match _path.rfind('/') {
        Some(idx) => &_path[..=idx],
        None => "/",
    };
    Some(format!("{scheme}://{authority}{base_dir}{location}"))
}

fn is_downgrade(from: &str, to: &str) -> bool {
    from.starts_with("https://") && to.starts_with("http://")
}

fn allow_private_url_fetch() -> bool {
    matches!(
        std::env::var("YANSHI_ALLOW_PRIVATE_URL_FETCH").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

fn fetch_ip_is_forbidden(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local() // 169.254/16 ⇒ 云元数据
                || octets[0] == 0 // 0.0.0.0/8「本机网络」整块（含未指定 0.0.0.0）
                || v4.is_broadcast()
                || v4.is_multicast()
                || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64) // 100.64/10 CGNAT
                || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)) // 198.18/15
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0) // 192.0.0/24
                || octets[0] >= 240 // 240/4 保留（含 255.255.255.255）
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return fetch_ip_is_forbidden(std::net::IpAddr::V4(v4));
            }
            let head = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (head & 0xfe00) == 0xfc00 // fc00::/7 唯一本地
                || (head & 0xffc0) == 0xfe80 // fe80::/10 链路本地
                || (head & 0xffc0) == 0xfec0 // fec0::/10 站点本地（已废弃）
        }
    }
}

fn url_host_port(url: &str) -> Option<(String, u16)> {
    let scheme = url_scheme(url)?;
    let rest = url.strip_prefix(&format!("{scheme}://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let default_port = if scheme == "https" { 443 } else { 80 };
    if let Some(stripped) = authority.strip_prefix('[') {
        let (host, tail) = stripped.split_once(']')?;
        let port = tail
            .strip_prefix(':')
            .and_then(|text| text.parse().ok())
            .unwrap_or(default_port);
        return Some((host.to_owned(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Some((host.to_owned(), port.parse().ok()?)),
        _ => Some((authority.to_owned(), default_port)),
    }
}

fn ensure_public_fetch_target(url: &str) -> Result<()> {
    if allow_private_url_fetch() {
        return Ok(());
    }
    let Some((host, port)) = url_host_port(url) else {
        crate::tools::bail_invalid!("拉取失败（地址）：URL 里解析不出主机：{url}");
    };
    let addresses: Vec<std::net::IpAddr> = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|error| {
                crate::tools::err_detail!(Degraded, format!("拉取失败（解析）：{host} ⇒ {error}"))
            })?
            .map(|address| address.ip())
            .collect(),
    };
    if addresses.is_empty() {
        return Err(crate::tools::err_detail!(
            Degraded,
            format!("拉取失败（解析）：{host} 没有解析到任何地址")
        ));
    }
    if let Some(ip) = addresses.iter().find(|ip| fetch_ip_is_forbidden(**ip)) {
        crate::tools::bail_invalid!("拉取失败（内网地址）：{url} 解析到 {ip} ⇒ 默认禁止访问私网/环回/链路本地（SSRF）；本机调试可设 YANSHI_ALLOW_PRIVATE_URL_FETCH=1" );
    }
    Ok(())
}

/// 按设计 4.3 的定版常量拉取一个 URL（见 [`fetch_url_with`]）。
pub fn fetch_url(url: &str) -> Result<FetchedUrl> {
    fetch_url_with(url, max_upload_bytes(), CONNECT_TIMEOUT, TOTAL_TIMEOUT)
}

/// [`fetch_url`] 的可调版本：超时做成参数只是为了让判据能在毫秒级造出
pub fn fetch_url_with(
    url: &str,
    cap: usize,
    connect_timeout: Duration,
    total_timeout: Duration,
) -> Result<FetchedUrl> {
    if let Some(scheme) = url_scheme(url) {
        if scheme != "http" && scheme != "https" {
            return Err(YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!(
                    "拉取失败（协议）：只接受 http:// 与 https://，本次是 {scheme}://（本地文件请走 path 的路径形态，不要用 URL 绕）"
                )),
            ));
        }
    } else {
        crate::tools::bail_invalid!("拉取失败（协议）：URL 形态不正确：{url}");
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(connect_timeout))
        .timeout_global(Some(total_timeout))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .into();
    let mut current = url.to_owned();
    let mut hops = 0u32;
    loop {
        ensure_public_fetch_target(&current)?;
        let mut response = match agent.get(&current).call() {
            Ok(response) => response,
            Err(error) => {
                return Err(map_fetch_error(
                    &current,
                    &error,
                    connect_timeout,
                    total_timeout,
                ))
            }
        };
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let Some(location) = location else {
                return Err(crate::tools::err_detail!(
                    Degraded,
                    format!(
                        "拉取失败（HTTP 状态）：{current} ⇒ HTTP {status}（重定向但没有 Location）"
                    )
                ));
            };
            hops += 1;
            if hops > MAX_REDIRECTS {
                crate::tools::bail_invalid!(
                    "拉取失败（重定向）：{url} 跟随超过 {MAX_REDIRECTS} 跳"
                );
            }
            let next = resolve_location(&current, &location).ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("拉取失败（重定向）：{current} 的 Location 无法解析：{location}")
                )
            })?;
            if !is_http_url(&next) {
                crate::tools::bail_invalid!(
                    "拉取失败（重定向）：{current} ⇒ {next} 不是 http(s)，已拒绝跟随"
                );
            }
            if is_downgrade(&current, &next) {
                crate::tools::bail_invalid!(
                    "拉取失败（重定向）：{current} ⇒ {next} 是 https→http 降级，已拒绝跟随"
                );
            }
            current = next;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(crate::tools::err_detail!(
                Degraded,
                format!("拉取失败（HTTP 状态）：{current} ⇒ HTTP {status}")
            ));
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if let Some(ct) = content_type.as_deref() {
            let base = ct
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !base.starts_with("image/") && base != "application/octet-stream" {
                crate::tools::bail_invalid!("拉取失败（类型）：{current} 的 Content-Type 是 {ct}，只接受 image/* 或 application/octet-stream" );
            }
        }
        if let Some(len) = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<usize>().ok())
        {
            if len > cap {
                return Err(crate::tools::err_detail!(
                    ResourceExhausted,
                    format!("拉取失败（超限）：{current} 声明 {len} 字节，超过上限 {cap}")
                ));
            }
        }
        let mut bytes = Vec::new();
        let mut reader = response.body_mut().as_reader();
        let mut chunk = [0u8; 64 * 1024];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&chunk[..n]);
                    if bytes.len() > cap {
                        return Err(crate::tools::err_detail!(
                            ResourceExhausted,
                            format!(
                                "拉取失败（超限）：{current} 的响应超过上限 {cap} 字节（已断开）"
                            )
                        ));
                    }
                }
                Err(error) => {
                    return Err(crate::tools::err_detail!(
                        Degraded,
                        format!("拉取失败（连接）：{current} 读取中断 ⇒ {error}")
                    ));
                }
            }
        }
        let detected = detect_format(&bytes);
        let declared_image = content_type
            .as_deref()
            .map(|ct| {
                ct.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("image/")
            })
            .unwrap_or(false);
        if declared_image && detected.is_none() {
            crate::tools::bail_invalid!(
                "拉取失败（类型）：{current} 声明了图片类型，但字节的 magic 不是任何已知图片格式"
            );
        }
        let mismatch = content_type_mismatch(content_type.as_deref(), detected);
        return Ok(FetchedUrl {
            bytes,
            final_url: current,
            content_type,
            detected_format: detected,
            content_type_mismatch: mismatch,
        });
    }
}

fn map_fetch_error(
    url: &str,
    error: &ureq::Error,
    connect_timeout: Duration,
    total_timeout: Duration,
) -> YanshiError {
    match error {
        ureq::Error::Timeout(kind) => crate::tools::err_detail!(
            Degraded,
            format!(
                "拉取失败（超时）：{url} 在 {kind} 阶段超过时限（连接 {}s／总 {}s）",
                connect_timeout.as_secs(),
                total_timeout.as_secs(),
            )
        ),
        other => crate::tools::err_detail!(Degraded, format!("拉取失败（连接）：{url} ⇒ {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_gate_only_accepts_http_and_https() {
        assert!(is_http_url("http://a/b.png"));
        assert!(is_http_url("https://a/b.png"));
        assert!(!is_http_url("file:///a/b.png"));
        assert_eq!(url_scheme("file:///a/b.png"), Some("file"));
        assert_eq!(url_scheme("/plain/path.png"), None);
        assert_eq!(url_scheme("C:\\win\\path.png"), None);
    }

    #[test]
    fn relative_path_resolves_against_root_not_cwd() {
        let root =
            std::env::temp_dir().join(format!("yanshi-file-source-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("pic.bin"), b"from-root").unwrap();
        let decoy = std::env::current_dir()
            .unwrap()
            .join(format!("yanshi_cwd_decoy_{}.bin", std::process::id()));
        let decoy_preexisting = decoy.exists();
        if !decoy_preexisting {
            std::fs::write(&decoy, b"from-cwd").unwrap();
        }
        let (bytes, resolved) =
            resolve_local_path("pic.bin", Some(&root), 1024).expect("root 内相对路径应可读");
        assert_eq!(bytes, b"from-root");
        assert!(resolved.starts_with(std::fs::canonicalize(&root).unwrap()));
        if !decoy_preexisting {
            let _ = std::fs::remove_file(&decoy);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exclusive_sources_error_when_more_than_one() {
        assert!(check_exclusive(&["path"]).is_ok());
        assert!(check_exclusive(&[]).is_ok());
        let err = check_exclusive(&["path", "data_base64"]).unwrap_err();
        assert!(format!("{err}").contains("只能给一个"), "{err}");
    }

    #[test]
    fn redirect_locations_resolve_against_current_url() {
        let cur = "http://h/a/b/img.png";
        assert_eq!(
            resolve_location(cur, "http://x/y.png").as_deref(),
            Some("http://x/y.png")
        );
        assert_eq!(
            resolve_location(cur, "//x/y.png").as_deref(),
            Some("http://x/y.png")
        );
        assert_eq!(
            resolve_location(cur, "/root.png").as_deref(),
            Some("http://h/root.png")
        );
        assert_eq!(
            resolve_location(cur, "next.png").as_deref(),
            Some("http://h/a/b/next.png")
        );
    }

    #[test]
    fn downgrade_is_only_https_to_http() {
        assert!(is_downgrade("https://h/a", "http://h/a"));
        assert!(!is_downgrade("http://h/a", "https://h/a"));
        assert!(!is_downgrade("https://h/a", "https://h/b"));
        assert!(!is_downgrade("http://h/a", "http://h/b"));
    }

    #[test]
    fn magic_detection_covers_the_stored_formats() {
        assert_eq!(detect_format(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(detect_format(b"\xff\xd8\xff\xe0rest"), Some("jpeg"));
        assert_eq!(detect_format(b"II*\x00rest"), Some("tiff"));
        assert_eq!(detect_format(b"MM\x00*rest"), Some("tiff"));
        assert_eq!(detect_format(b"8BPSrest"), Some("psd"));
        assert_eq!(detect_format(b"plain text"), None);
    }

    #[test]
    fn content_type_mismatch_compares_declared_against_magic() {
        assert!(content_type_mismatch(Some("image/png"), Some("jpeg")));
        assert!(!content_type_mismatch(Some("image/png"), Some("png")));
        assert!(!content_type_mismatch(
            Some("application/octet-stream"),
            Some("jpeg")
        ));
        assert!(!content_type_mismatch(None, Some("jpeg")));
        assert!(content_type_mismatch(
            Some("image/jpeg; charset=binary"),
            Some("png")
        ));
    }

    #[test]
    fn default_cap_is_256mib_and_check_size_enforces_it() {
        assert_eq!(DEFAULT_MAX_UPLOAD_BYTES, 256 * 1024 * 1024);
        if std::env::var("YANSHI_MAX_UPLOAD_BYTES").is_err() {
            assert_eq!(max_upload_bytes(), DEFAULT_MAX_UPLOAD_BYTES);
        }
        assert!(check_size("文件", 131_372_032, DEFAULT_MAX_UPLOAD_BYTES).is_ok());
        assert!(check_size("文件", 256 * 1024 * 1024, DEFAULT_MAX_UPLOAD_BYTES).is_ok());
        let err = check_size("文件", 256 * 1024 * 1024 + 1, DEFAULT_MAX_UPLOAD_BYTES).unwrap_err();
        assert_eq!(err.code, ErrorCode::ResourceExhausted);
        let text = format!("{err}");
        assert!(text.contains("268435457"), "{text}");
        assert!(text.contains("268435456"), "{text}");
    }

    #[test]
    fn ssrf_blocklist_covers_private_loopback_and_link_local() {
        use std::net::IpAddr;
        for text in [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "0.1.2.3",
            "0.255.255.255",
            "100.64.0.1",
            "198.18.0.1",
            "192.0.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fc00::1",
            "fe80::1",
            "fec0::1",
            "::ffff:127.0.0.1",
        ] {
            let ip: IpAddr = text.parse().unwrap();
            assert!(fetch_ip_is_forbidden(ip), "{text} 必须被拒");
        }
        for text in ["8.8.8.8", "1.1.1.1", "172.32.0.1", "2606:4700::1111"] {
            let ip: IpAddr = text.parse().unwrap();
            assert!(!fetch_ip_is_forbidden(ip), "{text} 是公网，必须放行");
        }
    }

    #[test]
    fn url_host_port_parses_userinfo_ipv6_and_default_ports() {
        assert_eq!(
            url_host_port("https://example.com/a.png"),
            Some(("example.com".to_owned(), 443))
        );
        assert_eq!(
            url_host_port("http://example.com:8080/a"),
            Some(("example.com".to_owned(), 8080))
        );
        assert_eq!(
            url_host_port("http://user:pass@example.com/x"),
            Some(("example.com".to_owned(), 80))
        );
        assert_eq!(
            url_host_port("http://[::1]:9000/x"),
            Some(("::1".to_owned(), 9000))
        );
        assert_eq!(
            url_host_port("http://[2606:4700::1111]/x"),
            Some(("2606:4700::1111".to_owned(), 80))
        );
    }

    #[test]
    fn fetch_url_refuses_link_local_metadata_endpoint_before_connecting() {
        if allow_private_url_fetch() {
            return;
        }
        let err = fetch_url("http://169.254.169.254/latest/meta-data/").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "{err}");
        assert!(format!("{err}").contains("内网地址"), "{err}");
        assert!(fetch_url("http://127.0.0.1:9/x.png").is_err());
    }

    #[test]
    fn resolve_local_image_path_enforces_sandbox_and_traversal() {
        let root = std::env::temp_dir().join(format!("yanshi_img_sb_{}", std::process::id()));
        let export_dir = root.join("exports");
        std::fs::create_dir_all(&export_dir).unwrap();
        let ok_file = root.join("ref.png");
        std::fs::write(&ok_file, b"png-bytes").unwrap();

        // 1. Valid file inside workspace root succeeds
        let (bytes, _) =
            resolve_local_image_path(ok_file.to_str().unwrap(), Some(&root), &export_dir, 1024)
                .expect("file inside root should succeed");
        assert_eq!(bytes, b"png-bytes");

        // 2. Parent traversal '..' is rejected
        assert!(resolve_local_image_path("../etc/passwd", Some(&root), &export_dir, 1024).is_err());

        // 3. file:// scheme is rejected
        assert!(
            resolve_local_image_path("file:///etc/passwd", Some(&root), &export_dir, 1024).is_err()
        );

        // 4. Arbitrary host file outside allowed roots is rejected
        if Path::new("/etc/hosts").exists() {
            assert!(
                resolve_local_image_path("/etc/hosts", Some(&root), &export_dir, 1024).is_err()
            );
        }

        // 5. Oversize file is rejected
        assert!(
            resolve_local_image_path(ok_file.to_str().unwrap(), Some(&root), &export_dir, 4)
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
