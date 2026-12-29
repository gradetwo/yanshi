//! Unit tests for `server.rs`.

#[cfg(test)]
mod secrets_tests {
    use super::super::secrets_equal;

    /// **密钥比较**：长度不等 ⇒ 假 ✓；逐字节相同 ⇒ 真 ✓；**同长度只差一个字节 ⇒ 假** ✓
    #[test]
    fn secrets_equal_accepts_only_byte_identical_same_length() {
        assert!(secrets_equal("abc123", "abc123"));
        assert!(!secrets_equal("abc12", "abc123"), "长度不等不许放行");
        assert!(!secrets_equal("abc124", "abc123"), "末位不同也必须判假");
        assert!(!secrets_equal("xbc123", "abc123"), "首位不同也必须判假");
        assert!(
            secrets_equal("", ""),
            "两个空串在语义上相等（空密钥在入口已被过滤 ✗⇒此处只测谓词）"
        );
    }
}

#[cfg(test)]
mod origin_tests {
    use super::super::{bind_host, host_is_trusted};

    /// **Host 回显白名单** ✓（审计 L-3）——只认本机／`--bind` 的具体主机／
    #[test]
    fn host_reflection_trusts_only_loopback_bind_and_declared_origin() {
        let bind = "127.0.0.1:8080";
        assert!(host_is_trusted("localhost:9000", bind));
        assert!(host_is_trusted("LOCALHOST", bind));
        assert!(host_is_trusted("127.0.0.1:8080", bind));
        assert!(host_is_trusted("127.8.9.10", bind));
        assert!(host_is_trusted("[::1]:8080", bind));
        assert!(
            host_is_trusted("10.0.0.5:9000", "10.0.0.5:9000"),
            "与 bind 一致"
        );

        assert!(!host_is_trusted("evil.example:8080", bind));
        assert!(!host_is_trusted("evil.example", bind));
        assert!(
            !host_is_trusted("0.0.0.0:8080", "0.0.0.0:8080"),
            "监听全部不是主机名"
        );
        assert!(!host_is_trusted("[::]:8080", "[::]:8080"));

        assert!(!host_is_trusted("127.0.0.1:8080/path", bind));
        assert!(!host_is_trusted("user@127.0.0.1:8080", bind));
        assert!(!host_is_trusted("127.0.0.1:8080\r\nX-Evil: 1", bind));
        assert!(!host_is_trusted("127.0.0.1:99999", bind));
        assert!(!host_is_trusted("127.0.0.1:0", bind));
        assert!(!host_is_trusted("::1:8080", bind), "未加方括号的 IPv6 不认");
        assert!(!host_is_trusted("[::1", bind));
        assert!(!host_is_trusted("", bind));

        assert_eq!(bind_host("0.0.0.0:8080"), None);
        assert_eq!(bind_host("[::]:8080"), None);
        assert_eq!(bind_host("192.168.1.9:8080"), Some("192.168.1.9"));
        assert_eq!(bind_host("[::1]:8080"), Some("::1"));
    }
}

#[cfg(test)]
mod tests {

    /// **页面与 SW 的缓存名必须逐字一致** ✓ —— 这是 (A)⑥「SW 升级不脏读」的核心不变量 ✓。
    #[test]
    fn the_page_and_the_service_worker_agree_on_the_shell_cache_name() {
        let sw = SERVICE_WORKER_JS.replace("__BUILD_ID__", BUILD_ID_TEXT);
        let page = crate::viewer::page_with_read_tools();
        let name_in = |text: &str| -> String {
            let prefix = "yanshi-shell-";
            let start = text
                .find(prefix)
                .unwrap_or_else(|| panic!("应含外壳缓存名前缀 {prefix} ✓"))
                + prefix.len();
            text[start..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
                .collect()
        };
        assert_eq!(
            name_in(&sw),
            name_in(&page),
            "页面与 SW 的缓存名必须一致 ✓（否则 SW 升级后会读到旧外壳 ⇒ 脏读 ✗）"
        );
        assert!(
            name_in(&sw).contains(BUILD_ID_TEXT),
            "缓存名里必须带构建标识 ✓ ⇒ 新构建自动作废旧外壳 ✓"
        );
    }

    /// **(A)① 的第一个可打包静态产物** ✓：Service Worker 必须是**独立文件** ✓、
    #[test]
    fn the_service_worker_is_a_separate_packable_asset() {
        let path = std::path::Path::new("assets/service-worker.js");
        assert!(
            path.is_file(),
            "(A)①：Service Worker 应是**独立资产文件**（可打包/可预缓存/可校验）✓"
        );
        let on_disk = std::fs::read_to_string(path).expect("应能读取资产文件");
        assert_eq!(
            on_disk, SERVICE_WORKER_JS,
            "二进制内嵌的内容必须与磁盘资产**逐字节一致** ✓"
        );
        assert!(
            on_disk.contains("__BUILD_ID__"),
            "SW 必须保留 __BUILD_ID__ 占位 ✓（它进缓存名 ⇒ 新构建自动作废旧外壳 ✓，即 (A)⑥ ✓）"
        );
        for url in [
            "/wasm/yanshi_wasm.js",
            "/wasm/yanshi_wasm_bg.wasm",
            "/brush-previews/index.json",
        ] {
            assert!(on_disk.contains(url), "SW 外壳清单应含 {url} ✓");
        }
    }

    use super::super::*;

    fn state() -> ServerState {
        let settings = DocumentSettings::default();
        let workspace = Workspace::in_memory(settings);
        let inflight = Arc::clone(workspace.inflight());
        ServerState {
            workspace: RwLock::new(workspace),
            inflight,
            registry: ToolRegistry::full(),
            options: HttpOptions {
                width: 32,
                height: 32,
                ..HttpOptions::default()
            },
            started_at: yanshi_core::now_ms(),
            requests: AtomicU64::new(0),
            connections: AtomicUsize::new(0),
            shutdown: AtomicBool::new(false),
            blob_roots_cache: Mutex::new(std::collections::HashMap::new()),
            derived_blobs: Mutex::new(DerivedBlobsCache {
                map: std::collections::HashMap::new(),
                order: std::collections::VecDeque::new(),
            }),
            event_notify: (Mutex::new(0), std::sync::Condvar::new()),
            reload_epoch: AtomicU64::new(0),
            watched_docs: Mutex::new(std::collections::HashSet::new()),
        }
    }

    /// **`GET /assets-index.json`** ✓：四类键、名字、字节数、排序、缺失目录 ⇒ `[]`。
    #[test]
    fn assets_index_lists_the_four_kinds_and_tolerates_missing_dirs() {
        let base = std::env::temp_dir().join(format!(
            "yanshi-assets-index-{}-{}",
            std::process::id(),
            yanshi_core::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&base);
        for sub in ["palettes", "textures", "brushes", "mediums"] {
            std::fs::create_dir_all(base.join(sub)).unwrap();
        }
        let write = |sub: &str, name: &str, len: usize| {
            std::fs::write(base.join(sub).join(name), vec![b'x'; len]).unwrap();
        };
        write("palettes", "b.gpl", 7);
        write("palettes", "a.gpl", 3);
        write("textures", "t.png", 11);
        write("brushes", "b.myb", 5);
        write("mediums", "m.wasm", 13);
        std::fs::create_dir_all(base.join("palettes").join("nested")).unwrap();

        let mut state = state();
        state.options.assets_dir = Some(base.clone());
        state.options.medium_dir = Some(base.join("mediums"));
        let response = route(&state, &request("GET", "/assets-index.json"));
        assert_eq!(response.status, 200, "路由必须存在（修复前是 404 ✗）");
        assert_eq!(response.content_type, "application/json; charset=utf-8");
        let value = body_json(&response);
        assert_eq!(
            value["palette"],
            json!([{ "name": "a.gpl", "bytes": 3 }, { "name": "b.gpl", "bytes": 7 }]),
            "palettes 按名字升序、只列直接子文件 ✓"
        );
        assert_eq!(value["texture"], json!([{ "name": "t.png", "bytes": 11 }]));
        assert_eq!(value["brush"], json!([{ "name": "b.myb", "bytes": 5 }]));
        assert_eq!(value["medium"], json!([{ "name": "m.wasm", "bytes": 13 }]));

        state.options.assets_dir = Some(base.join("does-not-exist"));
        state.options.medium_dir = None;
        let response = route(&state, &request("GET", "/assets-index.json"));
        assert_eq!(response.status, 200, "目录缺失不是错误 ✓");
        let value = body_json(&response);
        for key in ["palette", "texture", "brush", "medium"] {
            assert_eq!(value[key], json!([]), "{key} 缺失时必须是空数组 ✓");
        }

        assert_eq!(
            route(&state, &request("POST", "/assets-index.json")).status,
            405
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 介质资源名同样只接受裸文件名（审计 L-7：与 `texture_asset` 对齐 ✓）。
    #[test]
    fn medium_asset_rejects_separators_and_parent_refs() {
        let state = state();
        for bad in ["../x.wasm", "a/b.wasm", "..\\x.wasm", "a\\b.wasm", "x.bin"] {
            assert_eq!(
                medium_asset(&state, bad).status,
                400,
                "应拒绝非法介质名：{bad}"
            );
        }
        assert_eq!(medium_asset(&state, "missing.wasm").status, 404);
    }

    /// `HEAD` 必须与 `GET` 同状态码、同 `Content-Length`，但**不含响应体**。
    #[test]
    fn head_matches_get_headers_without_a_body() {
        let state = state();
        let mut get = request("GET", "/");
        get.path = "/".to_owned();
        let get_response = route(&state, &get);
        assert_eq!(get_response.status, 200);

        let mut head = request("HEAD", "/");
        head.path = "/".to_owned();
        let mut get_like = head.clone();
        get_like.method = crate::http::Method::Get;
        let head_response = route(&state, &get_like);
        assert_eq!(head_response.status, get_response.status);
        assert_eq!(
            head_response.body.len(),
            get_response.body.len(),
            "Content-Length 必须与 GET 一致"
        );

        let mut written = Vec::new();
        head_response.write_head(&mut written, false).unwrap();
        let text = String::from_utf8_lossy(&written);
        assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
        assert!(text.contains("Content-Length: "), "{text}");
        assert!(
            text.ends_with("\r\n\r\n"),
            "HEAD 响应不应包含响应体：{text}"
        );
    }

    fn request(method: &str, target: &str) -> Request {
        let raw = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        Request::read(&mut std::io::Cursor::new(raw.into_bytes()))
            .unwrap()
            .unwrap()
    }

    /// **`GET /api/tools` 必须与 MCP `tools/list` 是同一份** ✓（外部绘画 agent 实测的第一大摩擦 ✗）。
    #[test]
    fn the_tool_catalogue_is_served_over_http_and_matches_the_registry() {
        let state = state();
        let response = route(&state, &request("GET", "/api/tools"));
        assert_eq!(
            response.status, 200,
            "GET /api/tools 必须可用（修复前是 405 ✗）"
        );
        let value = body_json(&response);
        let listed: Vec<String> = value["tools"]
            .as_array()
            .expect("tools 应当是数组")
            .iter()
            .map(|tool| tool["name"].as_str().unwrap_or("").to_owned())
            .collect();
        let expected: Vec<String> = state
            .registry
            .tools()
            .iter()
            .map(|tool| tool.name.to_owned())
            .collect();
        assert_eq!(listed, expected, "HTTP 清单必须与注册表逐个相同 ✓");
        assert!(
            !listed.is_empty(),
            "清单不能是空的（空清单比没有清单更糟 ✗）"
        );
        for tool in value["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap_or("");
            assert!(
                tool["inputSchema"].is_object(),
                "{name} 必须带 inputSchema（否则 agent 只能去读源码 ✗）"
            );
            assert!(
                tool["description"].as_str().unwrap_or("").len() > 4,
                "{name} 必须有可读的 description ✓"
            );
        }
        assert!(
            value["profiles"].is_array(),
            "清单里应当带 profiles：{value}"
        );
    }

    /// **两级帮助：HTTP 详情与 `yanshi_help` 是同一份完整契约** ✓。
    #[test]
    fn tool_detail_matches_yanshi_help_full_contract() {
        let state = state();
        let detail = route(&state, &request("GET", "/api/tools/brush_stroke"));
        assert_eq!(detail.status, 200, "GET /api/tools/brush_stroke 必须可用");
        let body = body_json(&detail);
        let expected =
            yanshi_server::tools::tool_full_value("brush_stroke").expect("brush_stroke 有完整契约");
        assert_eq!(
            body, expected,
            "HTTP 详情必须 == tool_full_value（与 yanshi_help 同源）"
        );
        assert!(
            body["description"]
                .as_str()
                .unwrap_or("")
                .contains("MyPaint"),
            "详情的 description 必须是完整 summary"
        );
        assert!(body.get("example").is_some(), "详情必须带 example");
        assert!(
            body["inputSchema"]["properties"]["brush_params"]["description"].is_string(),
            "详情必须带 brush_params 的长描述"
        );
        let listed = route(&state, &request("GET", "/api/tools"));
        let slim = body_json(&listed)["tools"]
            .as_array()
            .expect("tools 是数组")
            .iter()
            .find(|tool| tool["name"] == "brush_stroke")
            .expect("清单里有 brush_stroke")
            .clone();
        assert!(
            slim["description"].as_str().unwrap_or("").chars().count() <= 120,
            "清单条目必须是摘要：{}",
            slim["description"]
        );
        assert!(slim.get("example").is_none(), "清单条目不许带 example");
        assert!(
            serde_json::to_string(&slim).expect("序列化").len()
                < serde_json::to_string(&body).expect("序列化").len(),
            "清单条目必须严格短于详情"
        );
        let unknown = route(&state, &request("GET", "/api/tools/frobnicate_canvas"));
        assert_eq!(unknown.status, 404, "未知工具名必须 404");
        assert!(
            serde_json::to_string(&body_json(&unknown))
                .expect("序列化")
                .contains("最接近的候选"),
            "404 正文要列出最接近的候选"
        );
    }

    /// 建一个文档并返回 Editor token（本模块多个测试需要）。
    fn editor_token(state: &ServerState, doc_id: &str) -> String {
        let mut workspace = state.workspace.write().unwrap();
        workspace
            .create_document(NewDocument::new(doc_id, 32, 32), "human:1", "session:test")
            .unwrap();
        workspace
            .issue_token(doc_id, "human:1", Role::Editor)
            .unwrap()
            .0
            .as_str()
            .to_owned()
    }

    /// 调一次工具并返回响应体。
    fn call_tool(
        state: &ServerState,
        doc_id: &str,
        token: &str,
        tool: &str,
        args: &Value,
    ) -> Value {
        let mut request = request(
            "POST",
            &format!("/api/tools/{tool}?doc={doc_id}&token={token}"),
        );
        request.body = serde_json::to_vec(args).unwrap();
        body_json(&route(state, &request))
    }

    /// 上传字节到 `POST /api/blob`。
    fn upload_blob(state: &ServerState, doc_id: &str, token: &str, bytes: Vec<u8>) -> Value {
        let mut request = request("POST", &format!("/api/blob?doc={doc_id}&token={token}"));
        request.body = bytes;
        body_json(&route(state, &request))
    }

    /// **上传 PNG 会自动归一化成原始 RGBA** ✓（设计 791 行 ✓）—— 这是**工具/API**那条路 ✓；
    #[test]
    fn uploading_a_png_stores_normalised_raw_pixels() {
        let state = state();
        let token = editor_token(&state, "doc_png");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../yanshi-render/tests/fixtures/large_rgb.png");
        let png = std::fs::read(&path).unwrap_or_else(|error| panic!("读取夹具 {path:?}：{error}"));
        let mut png_request = request("POST", &format!("/api/blob?doc=doc_png&token={token}"));
        png_request
            .headers
            .insert("content-type".to_owned(), "image/png".to_owned());
        png_request.body = png.clone();
        let uploaded = body_json(&route(&state, &png_request));
        assert_eq!(uploaded["ok"], json!(true), "{uploaded}");
        assert_eq!(
            uploaded["decoded_from"]["format"],
            json!("png"),
            "{uploaded}"
        );
        assert_eq!(uploaded["decoded_from"]["width"], json!(64), "{uploaded}");
        assert_eq!(uploaded["decoded_from"]["height"], json!(64), "{uploaded}");
        assert_eq!(
            uploaded["mime_type"],
            json!("image/x-yanshi-raw"),
            "{uploaded}"
        );
        assert_eq!(
            uploaded["size"],
            json!(64 * 64 * 4),
            "入库的应是解好的 RGBA：{uploaded}"
        );

        let mut broken_request = request("POST", &format!("/api/blob?doc=doc_png&token={token}"));
        broken_request
            .headers
            .insert("content-type".to_owned(), "image/png".to_owned());
        broken_request.body = png[..64].to_vec();
        let broken = route(&state, &broken_request);
        assert_eq!(broken.status, 400, "坏 PNG 应当是 400：{broken:?}");

        let mut jpeg_request = request("POST", &format!("/api/blob?doc=doc_png&token={token}"));
        jpeg_request
            .headers
            .insert("content-type".to_owned(), "image/jpeg".to_owned());
        jpeg_request.body = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0];
        assert_eq!(
            route(&state, &jpeg_request).status,
            400,
            "JPEG 应当被明确拒绝而不是静默入库"
        );
    }

    /// **RAW 上传只识别不展开**（设计 5.3，RAW 第二包）：合成 DNG 经
    #[cfg(feature = "raw")]
    #[test]
    fn uploading_a_raw_stores_it_verbatim_with_a_raw_summary() {
        use yanshi_raw::dng_fixture::{write_synthetic_dng, SyntheticDng};
        let state = state();
        let token = editor_token(&state, "doc_rawup");
        let spec = SyntheticDng {
            width: 8,
            height: 6,
            mosaic: vec![1024; 48],
            ..SyntheticDng::default()
        };
        let bytes = write_synthetic_dng(&spec);
        let uploaded = upload_blob(&state, "doc_rawup", &token, bytes.clone());
        assert_eq!(uploaded["ok"], json!(true), "{uploaded}");
        assert_eq!(
            uploaded["mime_type"],
            json!("image/x-yanshi-rawsrc"),
            "{uploaded}"
        );
        assert_eq!(
            uploaded["decoded_from"]["format"],
            json!("raw"),
            "{uploaded}"
        );
        assert_eq!(
            uploaded["decoded_from"]["make"],
            json!("YanshiFixture"),
            "{uploaded}"
        );
        assert_eq!(
            uploaded["size"],
            json!(bytes.len()),
            "RAW 必须原样存入（不展开、不转码）：{uploaded}"
        );
        let hash = uploaded["blob_hash"].as_str().unwrap().to_owned();
        let workspace = state.workspace.read().unwrap();
        let direct = workspace.store().put(&bytes).unwrap().to_string();
        assert_eq!(hash, direct, "HTTP 通道的 hash 必须等于内容寻址结果");
        let parsed: yanshi_core::BlobHash = hash.parse().unwrap();
        let stored = workspace.store().get(&parsed).unwrap();
        assert_eq!(stored, bytes, "存入字节必须与源逐字节相同");
    }

    /// feature 关：同一份 DNG 字节走 HTTP 上传**不被识别**——按声明 mime
    #[cfg(not(feature = "raw"))]
    #[test]
    fn uploading_a_raw_without_the_feature_behaves_like_the_baseline() {
        let state = state();
        let token = editor_token(&state, "doc_rawup_off");
        let mut bytes = b"II\x2a\x00".to_vec();
        bytes.extend_from_slice(&[7u8; 64]);
        let uploaded = upload_blob(&state, "doc_rawup_off", &token, bytes.clone());
        assert_eq!(uploaded["ok"], json!(true), "{uploaded}");
        assert_ne!(
            uploaded["mime_type"],
            json!("image/x-yanshi-rawsrc"),
            "关构建不许报 rawsrc：{uploaded}"
        );
        assert_eq!(uploaded["decoded_from"], Value::Null, "{uploaded}");
        assert_eq!(uploaded["size"], json!(bytes.len()), "{uploaded}");
    }

    #[test]
    fn copying_a_document_requires_the_source_token_and_produces_a_listed_copy() {
        let state = state();
        let token = editor_token(&state, "doc_src");
        assert_eq!(
            call_tool(
                &state,
                "doc_src",
                &token,
                "create_layer",
                &json!({"layer_id": "L"})
            )["ok"],
            json!(true)
        );
        assert_eq!(
            call_tool(
                &state,
                "doc_src",
                &token,
                "fill",
                &json!({"layer_id": "L",
                        "data": {"color": {"r": 10, "g": 90, "b": 200, "a": 255},
                                 "region": {"x": 0, "y": 0, "w": 32, "h": 32}}})
            )["ok"],
            json!(true)
        );

        let mut create = request("POST", "/api/documents");
        create.body =
            serde_json::to_vec(&json!({"doc_id": "doc_copy_bad", "copy_from": "doc_src"})).unwrap();
        let denied = body_json(&route(&state, &create));
        assert_eq!(denied["ok"], json!(false), "缺少源令牌应被拒绝：{denied}");

        let mut create = request("POST", "/api/documents");
        create.body = serde_json::to_vec(&json!({
            "doc_id": "doc_copy_ok", "copy_from": "doc_src", "from_token": token
        }))
        .unwrap();
        let copied = body_json(&route(&state, &create));
        assert_eq!(copied["ok"], json!(true), "另存为副本应成功：{copied}");
        assert!(
            copied["copied_atoms"].as_u64().unwrap_or(0) >= 1,
            "{copied}"
        );
        let copy_token = copied["token"].as_str().expect("应返回副本令牌").to_owned();

        let listed = body_json(&route(&state, &request("GET", "/api/documents")));
        let ids: Vec<String> = listed["documents"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["doc_id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            ids.contains(&"doc_copy_ok".to_owned()),
            "文档列表应含副本：{listed}"
        );
        assert_eq!(
            call_tool(
                &state,
                "doc_copy_ok",
                &copy_token,
                "create_layer",
                &json!({"layer_id": "L2"})
            )["ok"],
            json!(true),
            "副本应可用自己的令牌继续编辑"
        );
    }

    #[test]
    fn uploaded_blob_can_be_imported_and_renders_pixels() {
        let state = state();
        let token = editor_token(&state, "doc_import");

        let mut pixels = Vec::new();
        for _ in 0..16 {
            pixels.extend_from_slice(&[220, 30, 40, 255]);
        }
        let uploaded = upload_blob(&state, "doc_import", &token, pixels.clone());
        assert_eq!(uploaded["ok"], json!(true), "{uploaded}");
        assert_eq!(uploaded["size"], json!(pixels.len()), "{uploaded}");
        let hash = uploaded["blob_hash"]
            .as_str()
            .expect("应返回 blob_hash")
            .to_owned();

        assert_eq!(
            call_tool(
                &state,
                "doc_import",
                &token,
                "create_layer",
                &json!({"layer_id": "L"})
            )["ok"],
            json!(true)
        );
        let imported = call_tool(
            &state,
            "doc_import",
            &token,
            "import_image",
            &json!({
                "layer_id": "L",
                "bitmap": {"blob_hash": hash, "size": pixels.len(), "mime_type": "image/x-yanshi-raw"},
                "region": {"x": 0, "y": 0, "w": 4, "h": 4}
            }),
        );
        assert_eq!(imported["ok"], json!(true), "导入应成功：{imported}");

        let rendered = call_tool(
            &state,
            "doc_import",
            &token,
            "render_region",
            &json!({"region": {"x": 0, "y": 0, "w": 4, "h": 4}, "raw": true}),
        );
        assert_eq!(rendered["ok"], json!(true), "{rendered}");
        let raw_url = rendered["raw_url"]
            .as_str()
            .expect("应返回 raw_url")
            .to_owned();
        let hash = raw_url
            .trim_start_matches("/api/blob/")
            .split('?')
            .next()
            .unwrap_or_default()
            .to_owned();
        let bytes = state
            .workspace
            .read()
            .unwrap()
            .store()
            .get(&hash.parse().unwrap())
            .expect("应能取回原始像素");
        assert_eq!(bytes.len(), pixels.len(), "渲染字节数应与区域匹配");
        assert!(
            bytes[0] > 150 && bytes[1] < 120,
            "导入后的像素应偏红（实际 r={} g={}）—— 导入路径没有生效",
            bytes[0],
            bytes[1]
        );
    }

    #[test]
    fn blob_upload_rejects_an_empty_body() {
        let state = state();
        let token = editor_token(&state, "doc_import");
        let empty = upload_blob(&state, "doc_import", &token, Vec::new());
        assert_eq!(empty["ok"], json!(false), "空上传应被拒绝：{empty}");
    }

    #[test]
    fn health_and_viewer_do_not_require_tokens() {
        let state = state();
        let health = route(&state, &request("GET", "/health"));
        assert_eq!(health.status, 200);
        assert_eq!(body_json(&health)["ok"], json!(true));
        assert!(body_json(&health)["tools"].as_u64().unwrap() > 27);
        let health = body_json(&health);
        assert!(
            health["cache"]["used_bytes"].is_u64(),
            "缓存字段缺失：{health}"
        );
        assert!(
            health["cache"]["evictions"].is_u64(),
            "淘汰计数缺失：{health}"
        );
        assert_eq!(health["cache"]["tiles"], json!(0), "{health}");
        assert_eq!(
            health["cache"]["pixel_bytes_estimate"],
            json!(0),
            "{health}"
        );

        let viewer = route(&state, &request("GET", "/"));
        assert_eq!(viewer.status, 200);
        assert!(viewer.content_type.starts_with("text/html"));
        assert!(String::from_utf8_lossy(&viewer.body).contains("偃师"));
    }

    /// **对外绑定时 `/health` 只报存活状态** ✓（审计 L-2）：
    #[test]
    fn health_withholds_reconnaissance_on_a_public_bind() {
        let mut state = state();
        state.options.bind = "0.0.0.0:8080".to_owned();
        for target in ["/health", "/health?key=wrong", "/health?key=%20"] {
            let response = route(&state, &request("GET", target));
            assert_eq!(response.status, 200, "{target} 仍要活体可探");
            let health = body_json(&response);
            assert_eq!(health["ok"], json!(true), "{target}：{health}");
            assert_eq!(health["detail"], json!("withheld"), "{target}：{health}");
            assert!(
                health["note"]
                    .as_str()
                    .is_some_and(|note| note.contains("YANSHI_API_KEY")),
                "{target} 要说清怎么取完整信息：{health}"
            );
            assert!(
                health["wasm"].is_boolean(),
                "{target} 必须保留 wasm（查看器内核初始化的硬前置）：{health}"
            );
            for hidden in ["version", "commit", "built", "build", "tools", "profiles"] {
                assert!(
                    health.get(hidden).is_none(),
                    "{target} 不许报 {hidden}：{health}"
                );
            }
        }
        let mut header_key = request("GET", "/health");
        header_key
            .headers
            .insert("x-yanshi-key".to_owned(), "wrong".to_owned());
        assert_eq!(
            body_json(&route(&state, &header_key))["detail"],
            json!("withheld"),
            "X-Yanshi-Key 带错同样只报存活状态"
        );
    }

    /// 细节开关的**纯判据**：回环恒可见 ✓；对外必须"配了密钥且请求带对" ✓。
    #[test]
    fn health_detail_switch_depends_on_bind_and_key() {
        assert!(health_detail_allowed("127.0.0.1:8080", None, None));
        assert!(health_detail_allowed("localhost:8080", None, None));
        assert!(health_detail_allowed("[::1]:8080", None, None));
        assert!(!health_detail_allowed("0.0.0.0:8080", None, None));
        assert!(!health_detail_allowed("0.0.0.0:8080", Some("k"), None));
        assert!(!health_detail_allowed("0.0.0.0:8080", None, Some("k")));
        assert!(!health_detail_allowed("0.0.0.0:8080", Some("k"), Some("x")));
        assert!(health_detail_allowed("0.0.0.0:8080", Some("k"), Some("k")));
        assert!(!health_detail_allowed(
            "10.0.0.5:8080",
            Some("k"),
            Some("K")
        ));
        assert!(health_detail_allowed("127.0.0.1:0", None, None));
        assert!(health_detail_allowed("[::1]:0", None, None));
        assert!(!health_detail_allowed("0.0.0.0:0", None, None));
        assert!(bind_is_loopback("::1"), "未加方括号的 IPv6 也算");
        assert_eq!(bind_host("127.0.0.1:0"), Some("127.0.0.1"));
        assert_eq!(bind_host("[::1]:0"), Some("::1"));
        assert_eq!(bind_host("0.0.0.0:0"), None);
    }

    /// **05 复审 NEW-H2**：密钥渠道抽成一份判读 ✓，两头都给时**头优先** ✓
    #[test]
    fn api_key_channel_prefers_header_and_still_accepts_query() {
        let mut both = request("GET", "/health?key=qq");
        both.headers
            .insert("x-yanshi-key".to_owned(), "hh".to_owned());
        assert_eq!(
            provided_api_key(&both).as_deref(),
            Some("hh"),
            "两个都带 ⇒ 头优先"
        );

        let mut only_header = request("GET", "/health");
        only_header
            .headers
            .insert("x-yanshi-key".to_owned(), "hh".to_owned());
        assert_eq!(provided_api_key(&only_header).as_deref(), Some("hh"));

        let only_query = request("GET", "/health?key=qq");
        assert_eq!(provided_api_key(&only_query).as_deref(), Some("qq"));

        assert_eq!(provided_api_key(&request("GET", "/health")), None);
    }

    /// 错误里只报文件名 ✓（审计 L-2：不泄露 `--root`／安装目录 ✓）。
    #[test]
    fn asset_errors_report_only_the_file_name() {
        let label = asset_label(std::path::Path::new(
            "/home/someone/.local/share/yanshi/assets/brush/Round_Bl.myb",
        ));
        assert_eq!(label, "Round_Bl.myb");
        assert!(!label.contains('/'), "不许带路径分隔符：{label}");
    }

    #[test]
    fn document_creation_returns_token_and_url() {
        let state = state();
        let mut create = request("POST", "/api/documents");
        create.body = br#"{"doc_id":"doc_http","width":48,"height":48}"#.to_vec();
        create
            .headers
            .insert("content-length".to_owned(), create.body.len().to_string());
        let response = route(&state, &create);
        assert_eq!(response.status, 200);
        let body = body_json(&response);
        assert_eq!(body["doc_id"], json!("doc_http"));
        let token = body["token"].as_str().unwrap().to_owned();
        assert_eq!(token.len(), 64);
        assert!(body["url"].as_str().unwrap().contains("token="));
        assert_eq!(body["document"]["width"], json!(48));

        let again = route(&state, &create);
        assert_eq!(body_json(&again)["doc_id"], json!("doc_http"));
    }

    #[test]
    fn tools_require_valid_tokens_and_reject_unknown_ones() {
        let state = state();
        let mut create = request("POST", "/api/documents");
        create.body = br#"{"doc_id":"doc_auth"}"#.to_vec();
        let body = body_json(&route(&state, &create));
        let token = body["token"].as_str().unwrap().to_owned();

        let mut no_token = request("POST", "/api/tools/create_layer?doc=doc_auth");
        no_token.body = br#"{"layer_id":"layer_1"}"#.to_vec();
        let response = route(&state, &no_token);
        assert_eq!(response.status, 403);
        assert_eq!(
            body_json(&response)["error_code"],
            json!("permission_denied")
        );

        let bogus = "0".repeat(64);
        let mut bad = request(
            "POST",
            &format!("/api/tools/create_layer?doc=doc_auth&token={bogus}"),
        );
        bad.body = br#"{"layer_id":"layer_1"}"#.to_vec();
        assert_eq!(route(&state, &bad).status, 403);

        let mut good = request(
            "POST",
            &format!("/api/tools/create_layer?doc=doc_auth&token={token}"),
        );
        good.body = br#"{"layer_id":"layer_1"}"#.to_vec();
        let response = route(&state, &good);
        assert_eq!(response.status, 200, "{:?}", body_json(&response));
        assert_eq!(body_json(&response)["ok"], json!(true));
    }

    #[test]
    fn tool_errors_map_to_5_7_body_and_http_status() {
        let state = state();
        let mut create = request("POST", "/api/documents");
        create.body = br#"{"doc_id":"doc_err"}"#.to_vec();
        let token = body_json(&route(&state, &create))["token"]
            .as_str()
            .unwrap()
            .to_owned();

        let mut call = request(
            "POST",
            &format!("/api/tools/delete_object?doc=doc_err&token={token}"),
        );
        call.body = br#"{"object_id":"obj_missing"}"#.to_vec();
        let response = route(&state, &call);
        assert_eq!(response.status, 404);
        let body = body_json(&response);
        assert_eq!(body["error_code"], json!("reference_not_found"));

        let mut missing = request(
            "POST",
            &format!("/api/tools/delete_object?doc=doc_err&token={token}"),
        );
        missing.body = br#"{}"#.to_vec();
        assert_eq!(route(&state, &missing).status, 400);

        let mut unknown = request(
            "POST",
            &format!("/api/tools/inpaint_region?doc=doc_err&token={token}"),
        );
        unknown.body = br#"{}"#.to_vec();
        let response = route(&state, &unknown);
        assert_eq!(response.status, 400);
        assert!(body_json(&response)["context"]["detail"]
            .as_str()
            .unwrap()
            .contains("未知工具"));
    }

    #[test]
    fn unknown_routes_and_methods_are_reported() {
        let state = state();
        assert_eq!(route(&state, &request("GET", "/nope")).status, 404);
        let response = route(&state, &request("PUT", "/api/documents"));
        assert_eq!(response.status, 405);
        assert!(response.headers.iter().any(|(name, _)| name == "Allow"));
    }

    #[test]
    fn blob_urls_are_rewritten_with_doc_and_token() {
        let value = json!({
            "ok": true,
            "preview": {"thumb_url": "yanshi://blob/sha256:abc"},
            "list": ["yanshi://blob/sha256:def"],
            "other": "yanshi://doc/1",
        });
        let rewritten = rewrite_blob_urls(value, "doc_1", Some("tok"), None);
        assert_eq!(
            rewritten["preview"]["thumb_url"],
            json!("/api/blob/sha256:abc?doc=doc_1&token=tok")
        );
        assert_eq!(
            rewritten["list"][0],
            json!("/api/blob/sha256:def?doc=doc_1&token=tok")
        );
        assert_eq!(
            rewritten["other"],
            json!("yanshi://doc/1"),
            "非 blob URL 不改写"
        );
    }

    /// 口径钉死：缺省会话 = `Profile::DEFAULT` 常用集（Wang 2026-10-24 裁定）。
    #[test]
    fn default_http_profiles_match_default_composition() {
        let options = HttpOptions::default();
        assert_eq!(
            options.profiles,
            Profile::DEFAULT.to_vec(),
            "http 缺省组成必须是 Profile::DEFAULT"
        );
        let registry = ToolRegistry::with_profiles(&options.profiles);
        let mut groups: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for tool in registry.tools() {
            groups.insert(tool.profile.as_str());
        }
        assert!(groups.contains("core"));
        assert!(groups.contains("history"));
        assert!(groups.contains("changeset"));
        assert!(groups.contains("structure"));
        assert!(
            groups.contains("retouch"),
            "retouch 组必须默认启用：{groups:?}"
        );
        assert!(
            groups.contains("annotation")
                && groups.contains("collab")
                && groups.contains("conflict"),
            "面板三组必须在缺省内（评论/批注/冲突面板为必备面）：{groups:?}"
        );
        for required in [
            "add_adjustment",
            "add_filter",
            "update_filter",
            "list_effects",
            "begin_changeset",
        ] {
            assert!(
                registry.get(required).is_some(),
                "{required} 应在默认 profile 下可用"
            );
        }
        for name in yanshi_server::PHOTO_TOOLS {
            assert!(
                registry.get(name).is_some(),
                "缺省常用集必须包含 PHOTO_TOOLS 全部工具，缺 {name}"
            );
        }
        let full = ToolRegistry::full();
        let study_count = full
            .tools()
            .iter()
            .filter(|tool| tool.profile == Profile::Study)
            .count();
        assert!(
            study_count > 0,
            "全量里应有 Study 专属工具，否则缺省与全量的差无从解释"
        );
        assert_eq!(
            registry.tools().len() + study_count,
            full.tools().len(),
            "缺省工具数 + Study 专属工具数应与全量相等"
        );
        assert!(
            registry
                .tools()
                .iter()
                .all(|tool| tool.profile != Profile::Study),
            "缺省内不应有 Study 专属工具"
        );
    }

    #[test]
    fn routes_table_and_helpers() {
        let table = routes();
        assert!(table.contains_key("GET /ws?doc=&token="));
        assert!(table.contains_key("GET /api/tools/{name}"));
        assert!(owner_from_role(Role::Owner));
        assert!(!owner_from_role(Role::Editor));
        assert!(HttpOptions::help().contains("yanshi-serve"));
        let options = HttpOptions::parse_args([
            "--bind",
            "0.0.0.0:9000",
            "--doc",
            "d1",
            "--profile",
            "core,collab",
        ])
        .unwrap();
        assert_eq!(options.bind, "0.0.0.0:9000");
        assert_eq!(options.doc_id, "d1");
        assert!(options.profiles.contains(&Profile::Collab));
        assert!(HttpOptions::parse_args(["--bogus"]).is_err());
    }

    /// **上传上限的环境变量在锁下读写** ✓ —— 测试并行跑 ⇒ `set_var` 必须串行 ✓。
    static IMPORT_CAP_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 造一个**真的走 `Request::read`** 的分片请求（带 query 与二进制 body ✓）。
    fn chunk_request(upload_id: &str, offset: u64, body: Vec<u8>) -> Request {
        let head = format!(
            "POST /api/documents/import?upload={upload_id}&offset={offset} HTTP/1.1\r\n\
             Host: localhost\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut raw = head.into_bytes();
        raw.extend(body);
        Request::read(&mut std::io::Cursor::new(raw))
            .expect("分片请求应可解析")
            .expect("分片请求不应为空")
    }

    /// **会话必须有累计上限** ✓（第 1440 轮审计）：单片被 `MAX_BODY_BYTES` 封顶 ✓
    #[test]
    fn import_chunk_refuses_without_moving_the_offset_after_the_cumulative_cap() {
        let _guard = IMPORT_CAP_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::set_var("YANSHI_MAX_IMPORT_TOTAL_BYTES", "100");
        let mut root = std::env::temp_dir();
        root.push(format!(
            "yanshi-import-cap-{}",
            yanshi_core::Ulid::new().encode()
        ));
        std::fs::create_dir_all(&root).expect("建得出临时根目录");
        let begun = import_begin(&root);
        let begun_body = body_json(&begun);
        let upload_id = begun_body["upload_id"].as_str().unwrap_or("").to_owned();
        assert!(!upload_id.is_empty(), "begin 应回 upload_id");
        assert_eq!(
            begun_body["max_total_bytes"].as_u64(),
            Some(100),
            "begin 要把累计上限照实说 ⇒ 客户端才能在超限前响亮失败"
        );
        let first = import_chunk(
            &chunk_request(&upload_id, 0, vec![7u8; 60]),
            &root,
            &upload_id,
        );
        assert_eq!(
            first.status,
            200,
            "第一片应被接受：{}",
            String::from_utf8_lossy(&first.body)
        );
        assert_eq!(body_json(&first)["received"].as_u64(), Some(60));
        let second = import_chunk(
            &chunk_request(&upload_id, 60, vec![7u8; 60]),
            &root,
            &upload_id,
        );
        assert_ne!(second.status, 200, "超限的一片不许被接受");
        let refused = String::from_utf8_lossy(&second.body).into_owned();
        assert!(
            refused.contains("YANSHI_MAX_IMPORT_TOTAL_BYTES"),
            "错误要说出调什么：{refused}"
        );
        assert!(refused.contains("100"), "错误要说出上限：{refused}");
        let third = import_chunk(
            &chunk_request(&upload_id, 60, vec![7u8; 10]),
            &root,
            &upload_id,
        );
        assert_eq!(
            third.status,
            200,
            "拒绝不该写进磁盘 ⇒ 从 60 续传应成功：{}",
            String::from_utf8_lossy(&third.body)
        );
        assert_eq!(body_json(&third)["received"].as_u64(), Some(70));
        std::env::remove_var("YANSHI_MAX_IMPORT_TOTAL_BYTES");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// **上限的取值口径** ✓：未设／解析不出 ⇒ 缺省（与 `max_upload_bytes` 同口径 ✓）；
    #[test]
    fn import_total_cap_follows_env_and_falls_back_to_default() {
        let _guard = IMPORT_CAP_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::remove_var("YANSHI_MAX_IMPORT_TOTAL_BYTES");
        assert_eq!(
            max_import_total_bytes(),
            DEFAULT_MAX_IMPORT_TOTAL_BYTES,
            "未设时用缺省"
        );
        std::env::set_var("YANSHI_MAX_IMPORT_TOTAL_BYTES", "不是数");
        assert_eq!(
            max_import_total_bytes(),
            DEFAULT_MAX_IMPORT_TOTAL_BYTES,
            "解析不出按缺省（与 max_upload_bytes 口径一致）"
        );
        std::env::set_var("YANSHI_MAX_IMPORT_TOTAL_BYTES", "4096");
        assert_eq!(max_import_total_bytes(), 4096, "有效值必须生效");
        std::env::remove_var("YANSHI_MAX_IMPORT_TOTAL_BYTES");
    }

    /// **控制面也讲按文档边界** ✓（第 1440 轮审计）：`doc_id` 是入参 ✗ ⇒ 不设限时
    #[test]
    fn control_plane_refuses_cross_document_inflight_targets_for_non_owner() {
        let state = state();
        for role in [Role::Viewer, Role::Editor] {
            let (status, body) = control_plane(
                &state,
                role,
                "doc_a",
                "cancel_operation",
                &json!({"doc_id": "doc_b"}),
            )
            .expect("控制面应直接回答");
            assert_eq!(status, 403, "{role:?} 不许跨文档取消");
            let text = body.to_string();
            assert!(text.contains("doc_a"), "要说清已授权文档：{text}");
            assert!(text.contains("doc_b"), "要点名被请求文档：{text}");
            let (status, _) = control_plane(
                &state,
                role,
                "doc_a",
                "get_inflight",
                &json!({"doc_id": "*"}),
            )
            .expect("控制面应直接回答");
            assert_eq!(status, 403, "{role:?} 不许枚举全部文档");
        }
        let (status, body) =
            control_plane(&state, Role::Viewer, "doc_a", "get_inflight", &json!({}))
                .expect("控制面应直接回答");
        assert_eq!(status, 200, "自己文档的查询不许被拦：{body}");
        let (status, _) = control_plane(
            &state,
            Role::Editor,
            "doc_a",
            "cancel_operation",
            &json!({}),
        )
        .expect("控制面应直接回答");
        assert_eq!(status, 200, "自己文档的取消不许被拦");
        let (status, _) = control_plane(
            &state,
            Role::Owner,
            "doc_a",
            "get_inflight",
            &json!({"doc_id": "*"}),
        )
        .expect("控制面应直接回答");
        assert_eq!(status, 200, "owner 令牌仍应能枚举全部文档");
    }

    /// **门禁只挡它要挡的那两个动作** ✓（第 1440 轮审计的**过度拦截**回归锁）：
    #[test]
    fn control_plane_does_not_intercept_ordinary_tools_carrying_another_doc_id() {
        let state = state();
        for (role, name) in [
            (Role::Editor, "new_document"),
            (Role::Editor, "export_project"),
            (Role::Viewer, "get_document"),
        ] {
            assert!(
                control_plane(&state, role, "doc_a", name, &json!({"doc_id": "doc_b"})).is_none(),
                "{name} 的 `doc_id` 是它自己的参数 ⇒ 控制面不许代替它做越界判定（{role:?}）"
            );
        }
    }

    /// **回环绑定的豁免不豁免"外来 Origin 的浏览器"** ✓（DNS rebinding，第 1440 轮）：
    #[test]
    fn loopback_write_endpoints_demand_a_key_for_foreign_origin() {
        let state = state();
        let post = |origin: Option<&str>| {
            let raw = match origin {
                Some(origin) => format!(
                    "POST /api/documents HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nOrigin: {origin}\r\nContent-Length: 2\r\n\r\n{{}}"
                ),
                None => "POST /api/documents HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nContent-Length: 2\r\n\r\n{}"
                    .to_owned(),
            };
            let request = Request::read(&mut std::io::Cursor::new(raw.into_bytes()))
                .expect("请求应可解析")
                .expect("请求不应为空");
            route(&state, &request)
        };
        for origin in [
            "http://localhost:8080",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
        ] {
            let response = post(Some(origin));
            assert_eq!(response.status, 200, "本地 Origin {origin} 不许被拦");
        }
        assert_eq!(
            post(None).status,
            200,
            "不带 Origin 的客户端（curl）不许被拦"
        );
        let response = post(Some("http://evil.example:8080"));
        assert_ne!(response.status, 200, "外来 Origin 不许匿名拿到签发");
        let text = String::from_utf8_lossy(&response.body).into_owned();
        assert!(text.contains("YANSHI_API_KEY"), "错误要说出路：{text}");
        assert!(text.contains("Origin"), "错误要说出为什么被拒：{text}");
    }

    /// **`origin_is_local` 只看字面 host** ✓ —— 不许做"与 Host 一致就算同源"的相对判断 ✗：
    #[test]
    fn origin_is_local_judges_the_literal_host_not_the_pairing() {
        assert!(origin_is_local("http://localhost"));
        assert!(origin_is_local("http://LOCALHOST:8080"));
        assert!(origin_is_local("http://127.0.0.1:8080"));
        assert!(origin_is_local("http://127.2.3.4"), "127/8 全段都是回环");
        assert!(origin_is_local("http://[::1]:8080"));
        assert!(!origin_is_local("http://evil.example:8080"));
        assert!(!origin_is_local("http://10.0.0.5:8080"));
        assert!(
            !origin_is_local("http://127.evil.example"),
            "不许按长得像放行"
        );
        assert!(!origin_is_local("http://"), "空 host 不是本地");
    }

    #[test]
    fn p0_4_and_p1_12_read_only_lists_documents_and_api_sets_no_store() {
        let mut s = state();
        s.options.read_only = true;
        let parse_req = |raw: &[u8]| {
            let mut reader = std::io::BufReader::new(std::io::Cursor::new(raw));
            Request::read(&mut reader).unwrap().unwrap()
        };
        let get_docs = parse_req(b"GET /api/documents HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n");
        let resp = route(&s, &get_docs);
        assert_eq!(
            resp.status, 200,
            "GET /api/documents must work in --read-only mode"
        );
        assert!(
            resp.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store"),
            "all /api/* responses must default to Cache-Control: no-store"
        );
        let post_docs = parse_req(
            b"POST /api/documents HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nContent-Length: 2\r\n\r\n{}",
        );
        let resp_post = route(&s, &post_docs);
        assert_eq!(
            resp_post.status, 403,
            "POST /api/documents must be 403 in --read-only mode"
        );

        let get_health = parse_req(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n");
        let health_resp = route(&s, &get_health);
        assert_eq!(health_resp.status, 200);
        let body: Value = serde_json::from_slice(&health_resp.body).unwrap();
        assert!(body.get("max_body_bytes").is_some());
        assert!(body.get("max_upload_bytes").is_some());
        assert!(body.get("journal_fsync").is_some());
    }
}
