//! HTTP/1.1 请求解析与响应写出（零依赖）。

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

/// 请求体上限（32 MiB）——原子里的位图走 CAS，不从这里过。
pub const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;
/// 单行头部上限。
pub const MAX_LINE_BYTES: usize = 16 * 1024;
/// **头部总量上限** ✓（审计 L-5）：逐行 16 KiB 帽不够 —— 单连接可无限喂头部 ⇒ 内存无界 ✗。
pub const MAX_HEADER_TOTAL_BYTES: usize = 64 * 1024;
/// **头部条数上限** ✓（同上；`BTreeMap` 还会把同名头合并 ⇒ 只算行数 ✓）。
pub const MAX_HEADER_COUNT: usize = 100;

/// HTTP 方法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET。
    Get,
    /// POST。
    Post,
    /// PUT。
    Put,
    /// DELETE。
    Delete,
    /// OPTIONS。
    Options,
    /// HEAD。
    Head,
}

impl Method {
    /// 解析请求行方法。
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "OPTIONS" => Self::Options,
            "HEAD" => Self::Head,
            _ => return None,
        })
    }

    /// 字符串名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Options => "OPTIONS",
            Self::Head => "HEAD",
        }
    }
}

/// 已解析的请求。
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// 方法。
    pub method: Method,
    /// 原始路径（未解码）。
    pub path: String,
    /// 查询参数（已百分号解码）。
    pub query: BTreeMap<String, String>,
    /// 头部（键统一小写）。
    pub headers: BTreeMap<String, String>,
    /// 请求体。
    pub body: Vec<u8>,
}

impl Request {
    /// 解析请求（读取请求行、头部与请求体）。
    pub fn read<R: BufRead + std::io::Read>(reader: &mut R) -> io::Result<Option<Self>> {
        let request_line = loop {
            let (read, line) = read_line_bounded(reader, MAX_LINE_BYTES)?;
            if read == 0 {
                return Ok(None);
            }
            if line != "\r\n" && line != "\n" {
                break line;
            }
        };
        if request_line.len() > MAX_LINE_BYTES {
            return Err(invalid("请求行过长"));
        }
        let mut parts = request_line.trim_end().split(' ');
        let method_text = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        let version = parts.next().unwrap_or_default();
        let method = Method::parse(method_text).ok_or_else(|| invalid("不支持的 HTTP 方法"))?;
        if !version.starts_with("HTTP/1.") {
            return Err(invalid("只支持 HTTP/1.1"));
        }
        let (path, query_text) = match target.split_once('?') {
            Some((path, query)) => (path.to_owned(), query),
            None => (target.to_owned(), ""),
        };
        let query = parse_query(query_text);

        let mut headers = BTreeMap::new();
        let mut content_length_seen = 0usize;
        let mut header_bytes = 0usize;
        let mut header_count = 0usize;
        loop {
            let (read, line) = read_line_bounded(reader, MAX_LINE_BYTES)?;
            if read == 0 {
                break;
            }
            if line.len() > MAX_LINE_BYTES {
                return Err(invalid("头部过长"));
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            header_bytes = header_bytes.saturating_add(line.len());
            if header_bytes > MAX_HEADER_TOTAL_BYTES {
                return Err(invalid("头部总量过大"));
            }
            header_count += 1;
            if header_count > MAX_HEADER_COUNT {
                return Err(invalid("头部条数过多"));
            }
            if let Some((name, value)) = trimmed.split_once(':') {
                let name = name.trim().to_ascii_lowercase();
                if name == "content-length" {
                    content_length_seen += 1;
                }
                headers.insert(name, value.trim().to_owned());
            }
        }

        if content_length_seen > 1 {
            return Err(invalid("重复的 content-length"));
        }
        if headers.contains_key("content-length") && headers.contains_key("transfer-encoding") {
            return Err(invalid("content-length 与 transfer-encoding 同时出现"));
        }

        let mut body = Vec::new();
        if let Some(length) = headers.get("content-length") {
            let length: usize = length.parse().map_err(|_| invalid("Content-Length 非法"))?;
            if length > MAX_BODY_BYTES {
                return Err(invalid("请求体过大"));
            }
            body = Vec::with_capacity(length.min(64 * 1024));
            let mut remaining = length;
            let mut chunk = [0u8; 64 * 1024];
            while remaining > 0 {
                let want = remaining.min(chunk.len());
                reader.read_exact(&mut chunk[..want])?;
                body.extend_from_slice(&chunk[..want]);
                remaining -= want;
            }
        } else if headers
            .get("transfer-encoding")
            .map(|value| value.contains("chunked"))
            .unwrap_or(false)
        {
            return Err(invalid("暂不支持 chunked 请求体"));
        }
        Ok(Some(Self {
            method,
            path,
            query,
            headers,
            body,
        }))
    }

    /// 查询参数。
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }

    /// 头部（键大小写不敏感）。
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// 请求体按 JSON 解析。
    pub fn json(&self) -> serde_json::Result<serde_json::Value> {
        if self.body.is_empty() {
            return Ok(serde_json::json!({}));
        }
        serde_json::from_slice(&self.body)
    }

    /// 是否请求 WebSocket 升级。
    pub fn is_websocket_upgrade(&self) -> bool {
        self.header("upgrade")
            .map(|value| value.eq_ignore_ascii_case("websocket"))
            .unwrap_or(false)
            && self
                .header("connection")
                .map(|value| value.to_ascii_lowercase().contains("upgrade"))
                .unwrap_or(false)
    }

    /// 从 `Authorization: Bearer` 或 `?token=` 取令牌（12.7）。
    pub fn token(&self) -> Option<String> {
        if let Some(header) = self.header("authorization") {
            if let Some(token) = header.strip_prefix("Bearer ") {
                return Some(token.trim().to_owned());
            }
        }
        self.param("token").map(str::to_owned)
    }
}

/// 百分号解码 + `+` 视作空格的查询串解析。
pub fn parse_query(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(name), percent_decode(value));
    }
    map
}

/// 百分号解码（非法序列原样保留）；`+` 视作空格 ⇒ **查询串**语义。
pub fn percent_decode(text: &str) -> String {
    percent_decode_with(text, true)
}

/// 百分号解码**路径段**：与 [`percent_decode`] 的唯一区别是 `+` **保持字面**。
pub fn percent_decode_path(text: &str) -> String {
    percent_decode_with(text, false)
}

fn percent_decode_with(text: &str, plus_is_space: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 响应。
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// 状态码。
    pub status: u16,
    /// Content-Type。
    pub content_type: String,
    /// 头部（额外）。
    pub headers: Vec<(String, String)>,
    /// 响应体。
    pub body: Vec<u8>,
}

impl Response {
    /// JSON 响应（5.7 错误与 10.1 成功都走这里）。
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8".to_owned(),
            headers: Vec::new(),
            body: value.to_string().into_bytes(),
        }
    }

    /// 文本响应。
    pub fn text(status: u16, content_type: &str, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: content_type.to_owned(),
            headers: Vec::new(),
            body: body.into().into_bytes(),
        }
    }

    /// HTML 响应。
    pub fn html(body: impl Into<String>) -> Self {
        Self::text(200, "text/html; charset=utf-8", body)
    }

    /// 二进制响应。
    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: content_type.to_owned(),
            headers: Vec::new(),
            body,
        }
    }

    /// 追加头部。
    pub fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// 状态码原因短语。
    pub const fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            413 => "Payload Too Large",
            426 => "Upgrade Required",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "Unknown",
        }
    }

    /// 写入响应（始终 `Connection: close`，一个连接一个请求循环）。
    pub fn write<W: Write>(&self, writer: &mut W, keep_alive: bool) -> io::Result<()> {
        self.write_inner(writer, keep_alive, true)
    }

    /// 响应 `HEAD` 请求：头部（含 `Content-Length`）与 `GET` 完全一致，但**不写响应体**。
    /// 若客户端支持 gzip 且响应体为可压缩文本/JSON/JS/SVG/WASM（≥ 1024 字节），返回 gzip 压缩后的响应。
    pub fn maybe_gzip(mut self, accept_encoding: Option<&str>) -> Self {
        let accepts = accept_encoding.is_some_and(|v| {
            v.split(',').any(|part| {
                part.trim()
                    .split(';')
                    .next()
                    .is_some_and(|enc| enc.trim().eq_ignore_ascii_case("gzip"))
            })
        });
        if !accepts || self.body.len() < 1024 {
            return self;
        }
        if self
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-encoding"))
        {
            return self;
        }
        let ct = self.content_type.to_ascii_lowercase();
        let compressible = ct.starts_with("text/")
            || ct.starts_with("application/javascript")
            || ct.starts_with("application/json")
            || ct.starts_with("image/svg+xml")
            || ct.starts_with("application/wasm")
            || ct.starts_with("application/manifest+json");
        if !compressible {
            return self;
        }
        use std::collections::HashMap;
        use std::hash::{Hash as _, Hasher as _};
        use std::sync::{Mutex, OnceLock};
        type GzipCache = HashMap<(usize, u64), Vec<u8>>;
        static GZIP_CACHE: OnceLock<Mutex<GzipCache>> = OnceLock::new();
        let cache_key = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.body.hash(&mut h);
            (self.body.len(), h.finish())
        };
        let cached = GZIP_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .ok()
            .and_then(|map| map.get(&cache_key).cloned());
        let compressed = match cached {
            Some(bytes) => Some(bytes),
            None => {
                use flate2::write::GzEncoder;
                use flate2::Compression;
                let mut encoder =
                    GzEncoder::new(Vec::with_capacity(self.body.len() / 2), Compression::fast());
                if encoder.write_all(&self.body).is_ok() {
                    if let Ok(bytes) = encoder.finish() {
                        if bytes.len() < self.body.len() {
                            if let Ok(mut map) =
                                GZIP_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock()
                            {
                                if map.len() >= 128 {
                                    map.clear();
                                }
                                map.insert(cache_key, bytes.clone());
                            }
                            Some(bytes)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        };
        if let Some(bytes) = compressed {
            self.body = bytes;
            self.headers
                .push(("Content-Encoding".to_owned(), "gzip".to_owned()));
            if !self
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("vary"))
            {
                self.headers
                    .push(("Vary".to_owned(), "Accept-Encoding".to_owned()));
            }
        }
        self
    }

    /// 静态资源 ETag + 条件请求（304 Not Modified）+ 预压缩缓存 gzip。
    pub fn maybe_etag_and_gzip(
        mut self,
        request_path: &str,
        if_none_match: Option<&str>,
        accept_encoding: Option<&str>,
    ) -> Self {
        let is_static = self.status == 200
            && !self.body.is_empty()
            && !request_path.starts_with("/api/")
            && !request_path.starts_with("/ws");
        if is_static {
            let etag = if let Some((_, existing)) = self
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
            {
                existing.clone()
            } else {
                use std::hash::{Hash as _, Hasher as _};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                self.content_type.hash(&mut h);
                self.body.len().hash(&mut h);
                self.body.hash(&mut h);
                let tag = format!("W/\"{}-{:016x}\"", self.body.len(), h.finish());
                self.headers.push(("ETag".to_owned(), tag.clone()));
                tag
            };
            if let Some(inm) = if_none_match {
                let matched = inm.split(',').any(|part| {
                    let p = part.trim();
                    p == "*"
                        || p == etag
                        || p.trim_start_matches("W/") == etag.trim_start_matches("W/")
                });
                if matched {
                    self.status = 304;
                    self.body.clear();
                    return self;
                }
            }
        }
        self.maybe_gzip(accept_encoding)
    }

    /// 写出响应头（HEAD 请求用）。
    pub fn write_head<W: Write>(&self, writer: &mut W, keep_alive: bool) -> io::Result<()> {
        self.write_inner(writer, keep_alive, false)
    }

    fn write_inner<W: Write>(
        &self,
        writer: &mut W,
        keep_alive: bool,
        body: bool,
    ) -> io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: {}\r\n",
            self.status,
            self.reason(),
            self.content_type,
            self.body.len(),
            if keep_alive { "keep-alive" } else { "close" }
        );
        head.push_str("X-Content-Type-Options: nosniff\r\n");
        head.push_str("Referrer-Policy: no-referrer\r\n");
        head.push_str("X-Frame-Options: DENY\r\n");
        head.push_str("Content-Security-Policy: frame-ancestors 'none'\r\n");
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        writer.write_all(head.as_bytes())?;
        if body {
            writer.write_all(&self.body)?;
        }
        writer.flush()
    }

    /// 5.7 错误响应。
    pub fn from_error(error: &yanshi_core::YanshiError) -> Self {
        let status = match error.code {
            yanshi_core::ErrorCode::InvalidArgument => 400,
            yanshi_core::ErrorCode::PermissionDenied => 403,
            yanshi_core::ErrorCode::ReferenceNotFound => 404,
            yanshi_core::ErrorCode::MissingBakedBlob => 404,
            yanshi_core::ErrorCode::PreconditionFailed => 409,
            yanshi_core::ErrorCode::Conflict => 409,
            yanshi_core::ErrorCode::ResourceExhausted => 503,
            yanshi_core::ErrorCode::Degraded => 503,
            yanshi_core::ErrorCode::JobPending => 202,
            yanshi_core::ErrorCode::JobNotFound => 404,
            yanshi_core::ErrorCode::Busy => 409,
            yanshi_core::ErrorCode::Cancelled => 409,
        };
        Self::json(status, &error.to_response())
    }
}

/// 便捷：构造 `invalid_argument` 错误响应。
pub fn bad_request(detail: impl Into<String>) -> Response {
    Response::from_error(&yanshi_core::YanshiError::new(
        yanshi_core::ErrorCode::InvalidArgument,
        yanshi_core::ErrorContext::detail(detail),
    ))
}

/// 便捷：`permission_denied`。
pub fn forbidden(detail: impl Into<String>) -> Response {
    Response::from_error(&yanshi_core::YanshiError::new(
        yanshi_core::ErrorCode::PermissionDenied,
        yanshi_core::ErrorContext::detail(detail),
    ))
}

/// 便捷：`reference_not_found`。
pub fn not_found(detail: impl Into<String>) -> Response {
    Response::from_error(&yanshi_core::YanshiError::new(
        yanshi_core::ErrorCode::ReferenceNotFound,
        yanshi_core::ErrorContext::detail(detail),
    ))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn read_line_bounded<R: BufRead>(reader: &mut R, cap: usize) -> io::Result<(usize, String)> {
    let mut bytes: Vec<u8> = Vec::new();
    let mut one = [0u8; 1];
    loop {
        let n = reader.read(&mut one)?;
        if n == 0 {
            return Ok((bytes.len(), String::from_utf8_lossy(&bytes).into_owned()));
        }
        bytes.push(one[0]);
        if one[0] == b'\n' || bytes.len() > cap {
            return Ok((bytes.len(), String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn parse(raw: &str) -> Request {
        Request::read(&mut Cursor::new(raw.as_bytes()))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn parses_request_line_headers_and_body() {
        let request = parse(
            "POST /api/tools/draw_stroke?doc=d1&token=abc%2Bd HTTP/1.1\r\n\
             Host: 127.0.0.1:8080\r\n\
             Content-Type: application/json\r\n\
             Content-Length: 13\r\n\
             \r\n\
             {\"size\": 4.0}",
        );
        assert_eq!(request.method, Method::Post);
        assert_eq!(request.path, "/api/tools/draw_stroke");
        assert_eq!(request.param("doc"), Some("d1"));
        assert_eq!(request.param("token"), Some("abc+d"), "百分号解码");
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.json().unwrap()["size"], serde_json::json!(4.0));
    }

    #[test]
    fn token_comes_from_header_or_query() {
        let header = parse("GET /x?doc=d1 HTTP/1.1\r\nAuthorization: Bearer tok123\r\n\r\n");
        assert_eq!(header.token().as_deref(), Some("tok123"));
        let query = parse("GET /x?doc=d1&token=tok456 HTTP/1.1\r\n\r\n");
        assert_eq!(query.token().as_deref(), Some("tok456"));
        let none = parse("GET /x HTTP/1.1\r\n\r\n");
        assert!(none.token().is_none());
    }

    #[test]
    fn malformed_requests_are_rejected() {
        assert!(Request::read(&mut Cursor::new(b"BREW / HTTP/1.1\r\n\r\n".to_vec())).is_err());
        assert!(Request::read(&mut Cursor::new(b"GET / HTTP/2.0\r\n\r\n".to_vec())).is_err());
        assert!(Request::read(&mut Cursor::new(
            b"GET / HTTP/1.1\r\nContent-Length: abc\r\n\r\n".to_vec()
        ))
        .is_err());
        assert!(Request::read(&mut Cursor::new(Vec::new()))
            .unwrap()
            .is_none());
    }

    #[test]
    fn header_total_bytes_are_capped() {
        let long = "x".repeat(15 * 1024);
        let mut raw = String::from("GET / HTTP/1.1\r\n");
        for i in 0..5 {
            raw.push_str(&format!("X-Pad-{i}: {long}\r\n"));
        }
        raw.push_str("\r\n");
        let err = Request::read(&mut Cursor::new(raw.into_bytes())).unwrap_err();
        assert!(err.to_string().contains("头部总量过大"), "{err}");

        let mut ok = String::from("GET / HTTP/1.1\r\n");
        for i in 0..4 {
            ok.push_str(&format!("X-Pad-{i}: {long}\r\n"));
        }
        ok.push_str("\r\n");
        assert!(Request::read(&mut Cursor::new(ok.into_bytes()))
            .unwrap()
            .is_some());
    }

    #[test]
    fn header_count_is_capped() {
        let mut raw = String::from("GET / HTTP/1.1\r\n");
        for i in 0..=MAX_HEADER_COUNT {
            raw.push_str(&format!("X-H-{i}: v\r\n"));
        }
        raw.push_str("\r\n");
        let err = Request::read(&mut Cursor::new(raw.into_bytes())).unwrap_err();
        assert!(err.to_string().contains("头部条数过多"), "{err}");

        let mut ok = String::from("GET / HTTP/1.1\r\n");
        for i in 0..MAX_HEADER_COUNT {
            ok.push_str(&format!("X-H-{i}: v\r\n"));
        }
        ok.push_str("\r\n");
        assert!(Request::read(&mut Cursor::new(ok.into_bytes()))
            .unwrap()
            .is_some());
    }

    #[test]
    fn websocket_upgrade_detection() {
        let upgrade = parse(
            "GET /ws?doc=d1 HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        );
        assert!(upgrade.is_websocket_upgrade());
        let plain = parse("GET /ws HTTP/1.1\r\n\r\n");
        assert!(!plain.is_websocket_upgrade());
    }

    #[test]
    fn query_and_percent_decoding_edge_cases() {
        let query = parse_query("a=1&b=hello+world&c=%E4%B8%AD%E6%96%87&d=&e&&f=%ZZ");
        assert_eq!(query["a"], "1");
        assert_eq!(query["b"], "hello world");
        assert_eq!(query["c"], "中文");
        assert_eq!(query["d"], "");
        assert_eq!(query["e"], "");
        assert_eq!(query["f"], "%ZZ", "非法转义原样保留");
        assert_eq!(percent_decode("100%25"), "100%");
    }

    #[test]
    fn response_serialization_has_required_headers() {
        let response = Response::json(200, &serde_json::json!({"ok": true}));
        let mut out = Vec::new();
        response.write(&mut out, false).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Type: application/json; charset=utf-8\r\n"));
        assert!(text.contains("Content-Length: 11\r\n"), "{text}");
        assert!(text.contains("Connection: close\r\n"));
        assert!(
            text.contains("X-Content-Type-Options: nosniff\r\n"),
            "{text}"
        );
        assert!(text.contains("Referrer-Policy: no-referrer\r\n"), "{text}");
        assert!(text.contains("X-Frame-Options: DENY\r\n"), "{text}");
        assert!(
            text.contains("Content-Security-Policy: frame-ancestors 'none'\r\n"),
            "{text}"
        );
        assert!(text.ends_with("{\"ok\":true}"));

        let forbidden = Response::from_error(&yanshi_core::YanshiError::new(
            yanshi_core::ErrorCode::PermissionDenied,
            yanshi_core::ErrorContext::detail("缺少 capability token"),
        ));
        assert_eq!(forbidden.status, 403);
        let body: serde_json::Value = serde_json::from_slice(&forbidden.body).unwrap();
        assert_eq!(body["error_code"], "permission_denied");
    }

    #[test]
    fn error_codes_map_to_http_status() {
        let cases = [
            (yanshi_core::ErrorCode::InvalidArgument, 400),
            (yanshi_core::ErrorCode::PermissionDenied, 403),
            (yanshi_core::ErrorCode::ReferenceNotFound, 404),
            (yanshi_core::ErrorCode::Conflict, 409),
            (yanshi_core::ErrorCode::ResourceExhausted, 503),
        ];
        for (code, expected) in cases {
            let response = Response::from_error(&yanshi_core::YanshiError::new(
                code,
                yanshi_core::ErrorContext::default(),
            ));
            assert_eq!(response.status, expected, "{code:?}");
        }
        assert_eq!(bad_request("x").status, 400);
        assert_eq!(forbidden("x").status, 403);
        assert_eq!(not_found("x").status, 404);
    }

    /// 第 1440 轮审计：**慢滴超长行不再把整段读进内存** ✓。
    #[test]
    fn an_endless_slow_drip_line_is_stopped_at_the_cap() {
        let flood = vec![b'A'; 1024 * 1024];
        let mut cursor = std::io::Cursor::new(flood);
        let outcome = Request::read(&mut cursor);
        assert!(outcome.is_err(), "超长请求行必须报错");
        assert!(
            (cursor.position() as usize) <= MAX_LINE_BYTES + 2,
            "有上限读 ⇒ 只该消费 cap+1 字节，实测 {}",
            cursor.position()
        );
    }

    /// 头部行同口径 ✓：正常请求行 + 永不换行的 1 MiB 头部 ⇒ 在帽处止损 ✓。
    #[test]
    fn an_endless_header_line_is_stopped_at_the_cap() {
        let mut data = b"GET / HTTP/1.1\r\n".to_vec();
        data.extend_from_slice(b"X-Long: ");
        data.extend_from_slice(&vec![b'B'; 1024 * 1024]);
        let mut cursor = std::io::Cursor::new(data);
        let outcome = Request::read(&mut cursor);
        assert!(outcome.is_err(), "超长头部行必须报错");
        assert!(
            cursor.position() as usize <= 16 + MAX_LINE_BYTES + 64,
            "消费字节数应停在帽附近，实测 {}",
            cursor.position()
        );
    }

    /// 哨兵：正常请求照常解析（换行、空行、头部、EOF 语义与 `read_line` 一致 ✓）。
    #[test]
    fn ordinary_requests_still_parse() {
        let mut cursor = std::io::Cursor::new(b"GET /a?b=c HTTP/1.1\r\nHost: x\r\n\r\n".to_vec());
        let request = Request::read(&mut cursor).unwrap().expect("应当解析成功");
        assert_eq!(request.path, "/a");
        assert_eq!(request.param("b"), Some("c"));
        assert_eq!(request.headers.get("host").map(String::as_str), Some("x"));
    }

    /// **CL 与 TE 同时出现必须被拒** ✓（审计 P2-N2 回归判据；RFC 7230 §3.3.3）。
    #[test]
    fn cl_plus_te_is_rejected_as_a_smuggling_shape() {
        let raw = b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 13\r\n\
             Transfer-Encoding: chunked\r\n\r\n{\"size\": 4.0}"
            .to_vec();
        let error = Request::read(&mut std::io::Cursor::new(raw)).expect_err("CL+TE 必须报错");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("同时出现"), "{error}");
    }

    /// **重复 Content-Length 一律拒绝** ✓（审计 P2-N2 回归判据）。
    #[test]
    fn duplicate_content_length_is_rejected_even_when_equal() {
        let equal = b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\
             Content-Length: 5\r\n\r\nhello"
            .to_vec();
        let error =
            Request::read(&mut std::io::Cursor::new(equal)).expect_err("重复 CL（相等）必须报错");
        assert!(
            error.to_string().contains("重复的 content-length"),
            "{error}"
        );

        let conflicting = b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\
             Content-Length: 13\r\n\r\nhello"
            .to_vec();
        let error = Request::read(&mut std::io::Cursor::new(conflicting))
            .expect_err("重复 CL（冲突）必须报错");
        assert!(
            error.to_string().contains("重复的 content-length"),
            "{error}"
        );
    }

    /// 单个 CL 的哨兵 ⇒ 照旧按声明长度读请求体 ✓（互斥闸只拦「同现」✓）。
    #[test]
    fn single_content_length_still_parses() {
        let request = parse(
            "POST /api/tools/draw_stroke HTTP/1.1\r\nContent-Length: 13\r\n\r\n{\"size\": 4.0}",
        );
        assert_eq!(request.body.len(), 13);
    }
}
