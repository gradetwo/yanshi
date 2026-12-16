//! 静态与动态资产分发（WASM、笔刷、样本、调色板、纹理、字体、介质与品牌资源）。

use super::*;

pub(super) fn wasm_available(state: &ServerState) -> bool {
    state
        .options
        .wasm_dir
        .as_ref()
        .map(|dir| {
            dir.join("yanshi_wasm.js").is_file() && dir.join("yanshi_wasm_bg.wasm").is_file()
        })
        .unwrap_or(false)
}

pub(super) fn asset_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "（未知文件）".to_owned())
}

pub(super) fn wasm_asset(state: &ServerState, file: &str) -> Response {
    const ALLOWED: [(&str, &str); 4] = [
        ("yanshi_wasm.js", "text/javascript; charset=utf-8"),
        ("yanshi_wasm_bg.wasm", "application/wasm"),
        ("yanshi_wasm.d.ts", "text/plain; charset=utf-8"),
        ("yanshi_wasm_bg.wasm.d.ts", "text/plain; charset=utf-8"),
    ];
    /// **∴ 一段路径是否安全 ✗**（**∴ 只允许** `[A-Za-z0-9._-]`**✗ ＋ 非空 ＋ 不是 `.`／`..` ✓）★
    fn safe_segment(segment: &str) -> bool {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    }
    /// **∴ `snippets/<hash>/<name>.js` 是否为**合法的 wasm-bindgen 内联脚本** ✓**★
    fn is_snippet_asset(file: &str) -> bool {
        let parts: Vec<&str> = file.split('/').collect();
        parts.len() == 3
            && parts[0] == "snippets"
            && parts[1..].iter().all(|p| safe_segment(p))
            && parts[2].ends_with(".js")
    }
    if file.contains("..") || file.contains('\\') {
        return crate::http::bad_request("非法资源名");
    }
    let content_type = if let Some((_, ct)) = ALLOWED.iter().find(|(name, _)| *name == file) {
        *ct
    } else if is_snippet_asset(file) {
        "text/javascript; charset=utf-8"
    } else if file.contains('/') {
        return crate::http::bad_request("非法资源名");
    } else {
        return crate::http::not_found(format!("未知 WASM 资源 {file}"));
    };
    let Some(dir) = &state.options.wasm_dir else {
        return crate::http::not_found("服务端未启用 WASM 计算内核（--no-wasm）");
    };
    let path = dir.join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Response::bytes(200, content_type, bytes)
            .with_header("Cache-Control", "no-cache"),
        Err(_) => crate::http::not_found(format!(
            "WASM 产物缺失：{}（先运行 cargo build -p yanshi-wasm --target wasm32-unknown-unknown --release 与 wasm-bindgen）",
            asset_label(&path)
        )),
    }
}

pub(super) const SAMPLE_FILES: [&str; 6] = [
    "sample-oil.png",
    "sample-watercolor.png",
    "sample-brush.png",
    "sample-reference.png",
    "sample-lake.png",
    "sample-yanshi.png",
];

pub(super) fn brush_text_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..") || file.contains('/') || file.contains('\\') || !file.ends_with(".myb") {
        return crate::http::bad_request("非法笔刷名（只接受笔刷目录下的 *.myb）");
    }
    let Some(root) = state.options.assets_dir.as_ref() else {
        return crate::http::not_found("这一份服务端没有配置资产目录（--assets-dir）");
    };
    let mut path = root.join("brushes").join(file);
    if !path.exists() {
        let encoded = file.replace('%', "%25").replace('#', "%23");
        let pwa_restored = file.replace("_pct_", "%").replace("_n_", "#");
        let pwa_encoded = pwa_restored.replace('%', "%25").replace('#', "%23");
        for candidate in [&encoded, &pwa_restored, &pwa_encoded] {
            let alt = root.join("brushes").join(candidate);
            if alt.exists() {
                path = alt;
                break;
            }
        }
    }

    match std::fs::read(&path) {
        Ok(bytes) => {
            let reads_canvas = std::str::from_utf8(&bytes)
                .map(yanshi_server::tools::myb_text_reads_the_canvas)
                .unwrap_or(false);
            Response::bytes(200, "application/json; charset=utf-8", bytes).with_header(
                "X-Yanshi-Brush-Reads-Canvas",
                if reads_canvas { "1" } else { "0" },
            )
        }
        Err(_) => crate::http::not_found(format!("没有这支笔刷：{}", asset_label(&path))),
    }
}

pub(super) fn brush_preview_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..")
        || file.contains('/')
        || file.contains('\\')
        || !(file.ends_with(".png") || file.ends_with(".json") || file.ends_with(".svg"))
    {
        return crate::http::bad_request("非法预览文件名（只接受该目录下的 *.png / *.json）");
    }
    let Some(root) = state.options.assets_dir.as_ref() else {
        return crate::http::not_found("这一份服务端没有配置资产目录（--assets-dir）");
    };
    let path = root.join("brush-previews").join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Response::bytes(
            200,
            if file.ends_with(".json") {
                "application/json; charset=utf-8"
            } else if file.ends_with(".svg") {
                "image/svg+xml; charset=utf-8"
            } else {
                "image/png"
            },
            bytes,
        ),
        Err(_) => crate::http::not_found(format!("没有这张笔刷预览：{}", asset_label(&path))),
    }
}

pub(super) fn sample_asset(file: &str) -> Response {
    if !SAMPLE_FILES.contains(&file) {
        return crate::http::not_found(format!("没有这个示例画面：{file}"));
    }
    let dir = std::env::var("YANSHI_SAMPLE_DIR").unwrap_or_else(|_| "assets/samples".to_owned());
    let path = std::path::PathBuf::from(dir).join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Response::bytes(200, "image/png", bytes)
            .with_header("Cache-Control", "public, max-age=31536000, immutable"),
        Err(_) => crate::http::not_found(format!("示例画面缺失：{}", asset_label(&path))),
    }
}

pub(super) fn showcase_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..")
        || file.contains('/')
        || file.contains('\\')
        || !(file.ends_with(".png") || file.ends_with(".jpg") || file.ends_with(".mp4"))
    {
        return crate::http::bad_request(
            "非法展示文件名（只接受展示目录下的 *.png / *.jpg / *.mp4）",
        );
    }
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(root) = state.options.root.as_ref() {
        candidates.push(root.join("showcase").join(file));
    }
    if let Some(assets) = state.options.assets_dir.as_ref() {
        candidates.push(assets.join("showcase").join(file));
    }
    for path in &candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let content_type = if file.ends_with(".mp4") {
                "video/mp4"
            } else if file.ends_with(".jpg") {
                "image/jpeg"
            } else {
                "image/png"
            };
            return Response::bytes(200, content_type, bytes)
                .with_header("Cache-Control", "public, max-age=31536000, immutable");
        }
    }
    crate::http::not_found(format!(
        "没有这个展示文件：{file} ⇒ 内置的在 assets/showcase/ ✓"
    ))
}

pub(super) fn palette_asset(state: &ServerState, file: &str) -> Response {
    let ok_name = !file.is_empty()
        && !file.contains("..")
        && !file.contains('/')
        && !file.contains('\\')
        && (file.ends_with(".json") || file.ends_with(".gpl"));
    if !ok_name {
        return crate::http::bad_request("非法调色板名（只接受调色板目录下的 *.json／*.gpl）");
    }
    let content_type = if file.ends_with(".json") {
        "application/json"
    } else {
        "text/plain; charset=utf-8"
    };
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(root) = state.options.root.as_ref() {
        candidates.push(root.join("palettes").join(file));
    }
    if let Some(assets) = state.options.assets_dir.as_ref() {
        candidates.push(assets.join("palettes").join(file));
    }
    for path in &candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Response::bytes(200, content_type, bytes)
                .with_header("Cache-Control", "public, max-age=3600");
        }
    }
    crate::http::not_found(format!("调色板不存在：{file}"))
}

pub(super) fn texture_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..") || file.contains('/') || file.contains('\\') || !file.ends_with(".png") {
        return crate::http::bad_request("非法纹理名（只接受纹理目录下的 *.png）");
    }
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(root) = state.options.root.as_ref() {
        candidates.push(root.join("textures").join(file));
    }
    if let Some(assets) = state.options.assets_dir.as_ref() {
        candidates.push(assets.join("textures").join(file));
    }
    for path in &candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Response::bytes(200, "image/png", bytes)
                .with_header("Cache-Control", "public, max-age=31536000, immutable");
        }
    }
    crate::http::not_found(format!(
        "没有这张纹理：{file} ⇒ 先跑 list_assets 看有哪些（或 scripts/fetch-textures.sh 抓一批 ✓）"
    ))
}

pub(super) fn font_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..")
        || file.contains('/')
        || file.contains('\\')
        || !(file.ends_with(".ttf") || file.ends_with(".woff2"))
    {
        return crate::http::bad_request("非法字体名（只接受 assets/fonts 下的 *.ttf / *.woff2）");
    }
    let dir = state
        .options
        .assets_dir
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from("assets"));
    let path = dir.join("fonts").join(file);
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mime = if file.ends_with(".woff2") {
                "font/woff2"
            } else {
                "font/ttf"
            };
            Response::bytes(200, mime, bytes)
                .with_header("Cache-Control", "public, max-age=31536000, immutable")
        }
        Err(_) => crate::http::not_found(format!("没有这支字体：{file}")),
    }
}

pub(super) fn medium_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..") || file.contains('/') || file.contains('\\') || !file.ends_with(".wasm")
    {
        return crate::http::bad_request("非法介质资源名（只接受 assets/mediums 下的 *.wasm）");
    }
    let dir = state
        .options
        .medium_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from("assets/mediums"));
    let path = dir.join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Response::bytes(200, "application/wasm", bytes)
            .with_header("Cache-Control", "public, max-age=31536000, immutable"),
        Err(_) => crate::http::not_found(format!(
            "介质插件缺失：{}（先运行 make build-medium）",
            asset_label(&path)
        )),
    }
}

pub(super) fn assets_index(state: &ServerState) -> Response {
    let assets = state.options.assets_dir.clone();
    let mut textures: BTreeMap<String, u64> = BTreeMap::new();
    if let Some(root) = state.options.root.as_ref() {
        for (name, bytes) in index_entries(Some(&root.join("textures"))) {
            textures.entry(name).or_insert(bytes);
        }
    }
    if let Some(dir) = assets.as_ref() {
        for (name, bytes) in index_entries(Some(&dir.join("textures"))) {
            textures.entry(name).or_insert(bytes);
        }
    }
    let textures: Vec<(String, u64)> = textures.into_iter().collect();
    let palettes = index_entries(assets.as_ref().map(|dir| dir.join("palettes")).as_deref());
    let brushes = index_entries(assets.as_ref().map(|dir| dir.join("brushes")).as_deref());
    let mediums = index_entries(state.options.medium_dir.as_deref());
    Response::json(
        200,
        &json!({
            "palette": index_json(&palettes),
            "texture": index_json(&textures),
            "brush": index_json(&brushes),
            "medium": index_json(&mediums),
        }),
    )
    .with_header("Cache-Control", "no-cache")
}

pub(super) fn index_entries(dir: Option<&std::path::Path>) -> Vec<(String, u64)> {
    let Some(dir) = dir else { return Vec::new() };
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, u64)> = read
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((entry.file_name().to_string_lossy().into_owned(), meta.len()))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub(super) fn index_json(entries: &[(String, u64)]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|(name, bytes)| json!({ "name": name, "bytes": bytes }))
            .collect(),
    )
}

pub(super) const BRAND_FILES: [(&str, &str); 15] = [
    ("svg/favicon.svg", "image/svg+xml"),
    ("svg/icon-light.svg", "image/svg+xml"),
    ("svg/icon-dark.svg", "image/svg+xml"),
    ("svg/logo-horizontal.svg", "image/svg+xml"),
    ("svg/logo-horizontal-cn.svg", "image/svg+xml"),
    ("svg/logo-vertical.svg", "image/svg+xml"),
    ("svg/logo-primary.svg", "image/svg+xml"),
    ("svg/logo-ultra-mini.svg", "image/svg+xml"),
    ("svg/logo-mono-dark.svg", "image/svg+xml"),
    ("png/favicon-16.png", "image/png"),
    ("png/favicon-32.png", "image/png"),
    ("png/favicon-180.png", "image/png"),
    ("png/favicon.ico", "image/x-icon"),
    ("png/yanshi-icon-256.png", "image/png"),
    ("png/yanshi-icon-512.png", "image/png"),
];

/// **Service Worker**（离线优先 PWA 第一步）：缓存外壳，服务端不在时页面仍能打开。
pub const BUILD_ID_TEXT: &str = BUILD_ID;

pub(super) const BUILD_ID: &str = match option_env!("YANSHI_COMMIT") {
    Some(commit) => commit,
    None => env!("CARGO_PKG_VERSION"),
};

pub(super) const SERVICE_WORKER_JS: &str = include_str!("../assets/service-worker.js");

pub(super) const WEB_MANIFEST_JSON: &str = r##"{ "name": "偃师 Yanshi", "short_name": "偃师", "start_url": "/", "display": "standalone", "background_color": "#ffffff", "theme_color": "#ffffff", "icons": [ { "src": "/brand/svg/icon-light.svg", "sizes": "any", "type": "image/svg+xml" } ] }"##;

pub(super) fn brand_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..") {
        return crate::http::bad_request("非法资源名");
    }
    let Some((_, content_type)) = BRAND_FILES.iter().find(|(name, _)| *name == file) else {
        return crate::http::not_found(format!("未知品牌资源 {file}"));
    };
    let Some(dir) = &state.options.brand_dir else {
        return crate::http::not_found("服务端未启用品牌资源（--no-brand）");
    };
    let path = dir.join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Response::bytes(200, content_type, bytes)
            .with_header("Cache-Control", "public, max-age=3600"),
        Err(_) => crate::http::not_found(format!("品牌资源缺失：{}", asset_label(&path))),
    }
}
