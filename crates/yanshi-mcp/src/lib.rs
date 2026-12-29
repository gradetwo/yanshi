//! # 偃师 Yanshi MCP stdio 服务器

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use yanshi_server::DocumentSettings;
use yanshi_server::Workspace;
use yanshi_server::{Profile, ToolContext, ToolRegistry, ToolsListQuery};

/// MCP 协议版本（与 MCP 规范 2024-11-05 对齐）。
pub const PROTOCOL_VERSION: &str = "2024-11-05";
/// 支持协商的 MCP 协议版本列表（兼容 2025-06-18、2025-03-26 与 2024-11-05）。
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// 服务器名。
pub const SERVER_NAME: &str = "yanshi-mcp";
/// 服务器版本。
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
/// stdio JSON-RPC 单行上限。`batch` 一次塞几百笔时很容易超过旧的 64 KiB。
pub const MAX_STDIO_LINE_BYTES: usize = 8 * 1024 * 1024;
/// 超长且迟迟没有行尾时，最多再丢这么多字节，避免一行吃光内存。
pub const MAX_STDIO_DISCARD_BYTES: usize = 16 * 1024 * 1024;

/// JSON-RPC 错误码。
pub mod error_code {
    /// 解析错误。
    pub const PARSE_ERROR: i64 = -32700;
    /// 请求非法。
    pub const INVALID_REQUEST: i64 = -32600;
    /// 方法不存在。
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// 参数非法。
    pub const INVALID_PARAMS: i64 = -32602;
    /// 内部错误。
    pub const INTERNAL_ERROR: i64 = -32603;
}

/// 服务器选项。
#[derive(Debug, Clone)]
pub struct McpOptions {
    /// 持久化根目录（`None` 表示纯内存）。
    pub root: Option<std::path::PathBuf>,
    /// 资产目录（`--assets-dir` / `YANSHI_ASSETS_DIR` / 缺省 `"assets"`）——
    pub assets_dir: Option<std::path::PathBuf>,
    /// **这条路径是不是用户真的给过的** ✓（`--assets-dir` / `YANSHI_ASSETS_DIR` ✓，不是缺省 `"assets"` ✓）：
    pub assets_dir_explicit: bool,
    /// 默认文档 id（工具参数里的 `doc_id` 优先）。
    pub doc_id: String,
    /// 自动创建文档时的画布尺寸。
    pub width: u32,
    /// 高度。
    pub height: u32,
    /// 启用的 profile。
    pub profiles: Vec<Profile>,
    /// 是否等待渲染（`wait_for_render`，6.7）。
    pub wait_for_render: bool,
    /// 等待预算（毫秒）。
    pub wait_budget_ms: u64,
    /// 是否在 `tools/call` 结果里内嵌图像（≤512px）。
    pub inline_images: bool,
    /// **★ 是否监视 `--root/docs/*/atoms.jsonl`（`--watch`，默认 false ✗）★**
    pub watch: bool,
}

impl Default for McpOptions {
    fn default() -> Self {
        Self {
            root: None,
            assets_dir: Some(std::path::PathBuf::from("assets")),
            assets_dir_explicit: false,
            doc_id: "default".to_owned(),
            width: 1024,
            height: 1024,
            profiles: Profile::DEFAULT.to_vec(),
            wait_for_render: true,
            wait_budget_ms: 500,
            inline_images: true,
            watch: false,
        }
    }
}

impl McpOptions {
    /// 解析命令行参数（`--help` / `--version` 由调用方先行处理）。
    pub fn parse_args<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut options = Self::default();
        let mut assets_dir_from_cli = false;
        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            let arg = arg.as_ref();
            let mut take_value = |name: &str| -> Result<String, String> {
                iter.next()
                    .map(|value| value.as_ref().to_owned())
                    .ok_or_else(|| format!("{name} 需要一个取值"))
            };
            match arg {
                "--root" => options.root = Some(take_value("--root")?.into()),
                "--assets-dir" => {
                    options.assets_dir = Some(take_value("--assets-dir")?.into());
                    options.assets_dir_explicit = true;
                    assets_dir_from_cli = true;
                }
                "--doc" => options.doc_id = take_value("--doc")?,
                "--width" => {
                    options.width = take_value("--width")?
                        .parse()
                        .map_err(|_| "--width 必须是整数".to_owned())?
                }
                "--height" => {
                    options.height = take_value("--height")?
                        .parse()
                        .map_err(|_| "--height 必须是整数".to_owned())?
                }
                "--watch" => options.watch = true,
                "--profile" | "--profiles" => {
                    let list = take_value("--profile")?;
                    let mut profiles = Vec::new();
                    for name in list
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                    {
                        profiles
                            .extend(Profile::parse_list(name).map_err(|error| error.to_string())?);
                    }
                    if !profiles.is_empty() {
                        options.profiles = profiles;
                    }
                }
                "--no-wait" => options.wait_for_render = false,
                "--wait-budget" => {
                    options.wait_budget_ms = take_value("--wait-budget")?
                        .parse()
                        .map_err(|_| "--wait-budget 必须是整数".to_owned())?
                }
                "--no-inline-images" => options.inline_images = false,
                "--list-tools" => {}
                other => return Err(format!("未知参数 {other}")),
            }
        }
        if !assets_dir_from_cli {
            if let Ok(env_dir) = std::env::var("YANSHI_ASSETS_DIR") {
                if !env_dir.is_empty() {
                    options.assets_dir = Some(env_dir.into());
                    options.assets_dir_explicit = true;
                }
            }
        }
        Ok(options)
    }

    /// 帮助文本。
    pub const fn help() -> &'static str {
        "yanshi-mcp —— 偃师 Yanshi MCP stdio 服务器\n\
         \n\
         用法：yanshi-mcp [选项]\n\
         \n\
         选项：\n\
           --root <dir>          持久化根目录（缺省纯内存）\n\
           --assets-dir <dir>    资产目录（缺省 assets；也可设 YANSHI_ASSETS_DIR 环境变量）\n\
           --doc <id>            默认文档 id（缺省 default）\n\
           --width <n>           自动创建文档的宽（缺省 1024）\n\
           --height <n>          自动创建文档的高（缺省 1024）\n\
           --profile <list>      启用工具组，逗号分隔，可选：all,core,history,changeset,retouch,semantic,conflict,annotation,collab,structure,oil,watercolor,sketch,ink,pastel,photo,svg,study\n\
                                 （all = 全部已实现的组，即除 semantic 外；缺省 = default 常用集：core,history,changeset,retouch,annotation,collab,conflict,structure,photo；photo/svg 单独点名时按白名单收窄）\n\
           --no-wait             不等待渲染（立即返回 job_pending，由 Agent 轮询）\n\
           --wait-budget <ms>    wait_for_render 的等待预算（缺省 500）\n\
                                 **注意**：默认的等待只覆盖「这一笔的渲染」（rendered/job_status）\n\
                                 —— 它**不**等那张 256² 文档缩略图（缓存，按需产生；\n\
                                 要新鲜就调 get_document，它会当场重建；\n\
                                 get_render_status.thumbnail_current 会告诉你它是否落后）\n\
           --no-inline-images    关掉内嵌图像；**缺省是内嵌**（图片在 MCP 的 image 内容块里）\n\
           --watch               监视 --root/docs/*/atoms.jsonl；别的进程追加的原子也看得见\n\
                                 （**缺省关**；轮询到前进就重载该文档 ⇒ 磁盘当真相）\n\
           --list-tools          打印工具清单后退出\n\
           --help                显示帮助\n\
           --version             显示版本\n"
    }
}

/// MCP 服务器状态。
pub struct Server {
    options: McpOptions,
    registry: ToolRegistry,
    workspace: Workspace,
    initialized: bool,
    requests: u64,
    cancelled_requests: std::collections::HashSet<String>,
}

impl Server {
    /// 以选项构造（文件存储失败时回退内存并给出警告；**写锁冲突例外**，P-13：
    pub fn new(options: McpOptions) -> Result<Self, String> {
        let settings = DocumentSettings::default();
        let workspace = match &options.root {
            Some(root) => match Workspace::with_file_store(root.clone(), settings.clone()) {
                Ok(workspace) => workspace,
                Err(err) if err.code == yanshi_core::ErrorCode::Conflict => {
                    return Err(format!(
                        "{SERVER_NAME} 启动失败：{err}；若另有 yanshi-serve 在观察同一目录，请给 yanshi-serve 加上 --read-only --watch"
                    ));
                }
                Err(err) => {
                    return Err(format!(
                        "{SERVER_NAME} 启动失败：文件存储 {root} 初始化失败（{err}）",
                        root = root.display()
                    ));
                }
            },
            None => Workspace::in_memory(settings),
        }
        .with_assets_dir(match yanshi_server::service::resolve_assets_dir(
            options.assets_dir.clone(),
            options.assets_dir_explicit,
        )
        {
            (Some(resolved), note) => {
                yanshi_server::diagnostics::log_line(&note);
                Some(resolved)
            }
            (None, note) => return Err(note),
        });
        yanshi_server::diagnostics::log_line(format!(
            "{SERVER_NAME} {SERVER_VERSION} 启动（commit {}，root={}，doc={}，profiles={:?}，wait_for_render={}）",
            option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
            options
                .root
                .as_ref()
                .map(|root| root.display().to_string())
                .unwrap_or_else(|| "<内存>".to_owned()),
            options.doc_id,
            options.profiles.iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
            options.wait_for_render,
        ));
        let registry = ToolRegistry::with_profiles(&options.profiles);
        Ok(Self {
            options,
            registry,
            workspace,
            initialized: false,
            requests: 0,
            cancelled_requests: std::collections::HashSet::new(),
        })
    }

    /// 注册表。
    pub const fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// 工作区。
    pub const fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// 工作区（可变）。
    pub fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspace
    }

    /// 已处理请求数。
    pub const fn requests(&self) -> u64 {
        self.requests
    }

    /// 工具清单（不建工作区、不解析资产目录；`--list-tools` 用）。
    pub fn tools_list_for(profiles: &[Profile]) -> Value {
        ToolRegistry::with_profiles(profiles).tools_list_json()
    }

    /// 工具清单（`tools/list`，带查询）。
    pub fn tools_list_filtered(&self, query: &ToolsListQuery) -> Value {
        self.registry.tools_list_filtered(query)
    }

    /// 工具清单（`tools/list`）。
    pub fn tools_list(&self) -> Value {
        self.registry.tools_list_json()
    }

    /// 处理一条 JSON-RPC 消息；通知返回 `None`。
    pub fn handle_message(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        if method == "notifications/cancelled" {
            if let Some(req_id) = params.get("requestId") {
                self.cancelled_requests.insert(req_id.to_string());
            }
            return None;
        }
        if id.is_none() || method.starts_with("notifications/") {
            return None;
        }
        let id = id.unwrap_or(Value::Null);
        if self.cancelled_requests.remove(&id.to_string()) {
            return None;
        }
        self.requests += 1;

        let response = match method {
            "initialize" => {
                let already = self.initialized;
                self.initialized = true;
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(PROTOCOL_VERSION);
                let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                    requested
                } else {
                    PROTOCOL_VERSION
                };
                let mut result = json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {"listChanged": false},
                        "resources": {"listChanged": false}
                    },
                    "serverInfo": {"name": SERVER_NAME, "version": SERVER_VERSION},
                    "instructions": "偃师 Yanshi 无头绘画引擎。用 get_document/get_state 看状态，\
                                     用 draw_*/fill/erase 画，用 render_region 看预览，\
                                     重型操作用 get_job 轮询。"
                });
                if already {
                    result["note"] =
                        json!("会话已经初始化：重复 initialize 不改变会话状态，batch 照常执行");
                }
                Ok(result)
            }
            "ping" => Ok(json!({})),
            "resources/list" => Ok(json!({
                "resources": [{
                    "uri": "yanshi://document/current",
                    "name": "Current Yanshi Document State",
                    "mimeType": "application/json",
                }]
            })),
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
                if uri == "yanshi://document/current" {
                    let doc_summary = self
                        .workspace
                        .document(&self.options.doc_id)
                        .map(|doc| {
                            let state = doc.state();
                            json!({
                                "width": state.width,
                                "height": state.height,
                                "head_seq": doc.head_seq(),
                                "layers": state.layers.len(),
                                "objects": state.objects.len(),
                            })
                        });
                    let text = json!({
                        "doc_id": self.options.doc_id,
                        "server": SERVER_NAME,
                        "version": SERVER_VERSION,
                        "document": doc_summary,
                    })
                    .to_string();
                    Ok(json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": text,
                        }]
                    }))
                } else {
                    Err((error_code::INVALID_PARAMS, format!("未知资源 URI: {uri}")))
                }
            }
            "prompts/list" => Ok(json!({ "prompts": [] })),
            "logging/setLevel" => Ok(json!({})),
            "tools/list" => match ToolsListQuery::from_json(&params) {
                Ok(query) => Ok(self.tools_list_filtered(&query)),
                Err(message) => Err((error_code::INVALID_PARAMS, message)),
            },
            "tools/call" => self.tools_call(&params),
            other => Err((error_code::METHOD_NOT_FOUND, format!("未知方法 {other}"))),
        };

        Some(match response {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": code, "message": message},
            }),
        })
    }

    fn tools_call(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params.get("name").and_then(Value::as_str).ok_or((
            error_code::INVALID_PARAMS,
            "tools/call 缺少 name".to_owned(),
        ))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Err((
                error_code::INVALID_PARAMS,
                "tools/call 的 arguments 必须是对象".to_owned(),
            ));
        }
        let resolved_name = match name {
            "undo" => "undo_last",
            "redo" => "redo_last",
            other => other,
        };
        if self.registry.get(resolved_name).is_none() {
            return Err((
                error_code::INVALID_PARAMS,
                format!(
                    "未知工具 {name}（当前 profile：{}）",
                    self.registry
                        .profiles()
                        .iter()
                        .map(|profile| profile.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
            ));
        }

        let doc_id = arguments
            .get("doc_id")
            .and_then(Value::as_str)
            .unwrap_or(&self.options.doc_id)
            .to_owned();
        let pre_create = !self
            .registry
            .get(name)
            .is_some_and(|spec| spec.creates_own_document());
        let existed = pre_create && self.workspace.document_exists(&doc_id);
        if pre_create && self.workspace.document(&doc_id).is_none() {
            if doc_id != self.options.doc_id && !existed {
                let error = yanshi_core::YanshiError::new(
                    yanshi_core::ErrorCode::ReferenceNotFound,
                    yanshi_core::ErrorContext::detail(format!(
                        "文档 `{doc_id}` 不存在 ⇒ 为防止拼写错误静默建空白画布，普通工具不会自动新建非默认文档；请先用 `new_document` 创建，或用 `list_documents` 核对文档 id"
                    )),
                );
                return Ok(tool_error(&error.to_response()));
            }
            let spec = yanshi_server::NewDocument::new(
                doc_id.clone(),
                self.options.width,
                self.options.height,
            );
            if let Err(error) =
                self.workspace
                    .open_or_create(spec, "agent:mcp", &format!("session:{SERVER_NAME}"))
            {
                return Ok(tool_error(&error.to_response()));
            }
        }

        let open_documents = self.workspace.len();
        let facts = yanshi_server::SurfaceFacts {
            surface: "mcp".to_owned(),
            build: json!({
                "name": SERVER_NAME,
                "version": SERVER_VERSION,
                "commit": option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
                "built": option_env!("YANSHI_BUILD_TIME").unwrap_or("unknown"),
                "transport": "stdio",
            }),
            config: json!({
                "transport": "stdio (JSON-RPC，每行一条)",
                "root": self.options.root.as_ref().map(|root| root.display().to_string()),
                "doc_id": self.options.doc_id,
                "width": self.options.width,
                "height": self.options.height,
                "profiles": self.options.profiles.iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
                "wait_for_render": self.options.wait_for_render,
                "wait_budget_ms": self.options.wait_budget_ms,
                "inline_images": self.options.inline_images,
                "log_ring_capacity": yanshi_server::diagnostics::LOG_RING_CAPACITY,
            }),
            extra: json!({
                "requests": self.requests,
                "open_documents": open_documents,
            }),
            secrets: diagnostics_secrets(),
        };
        let mut context = ToolContext::new(
            &mut self.workspace,
            doc_id.clone(),
            "agent:mcp",
            format!("session:{SERVER_NAME}"),
        )
        .with_owner(true)
        .with_wait_for_render(self.options.wait_for_render, self.options.wait_budget_ms)
        .with_diagnostics_facts(facts);

        let mut result = self.registry.call(&mut context, resolved_name, &arguments);
        if name == "new_document" && result.get("ok") == Some(&json!(true)) {
            let switched = result
                .get("doc_id")
                .and_then(Value::as_str)
                .unwrap_or(&doc_id);
            self.options.doc_id = switched.to_owned();
        }
        if pre_create {
            if let Value::Object(map) = &mut result {
                map.insert("created".to_owned(), json!(!existed));
                map.insert("opened".to_owned(), json!(existed));
            }
        }
        Ok(tool_result(result, self.options.inline_images))
    }

    /// 处理一行输入，返回要写出的行（通知返回 `None`）。
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(error) => {
                return Some(
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {"code": error_code::PARSE_ERROR, "message": format!("JSON 解析失败: {error}")},
                    })
                    .to_string(),
                )
            }
        };
        if let Value::Array(items) = message {
            if items.is_empty() {
                return Some(
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {"code": error_code::INVALID_REQUEST, "message": "空 JSON-RPC 批量请求数组非法"},
                    })
                    .to_string(),
                );
            }
            let mut responses = Vec::with_capacity(items.len());
            for item in &items {
                if let Some(resp) = self.handle_message(item) {
                    responses.push(resp);
                }
            }
            return if responses.is_empty() {
                None
            } else {
                Some(Value::Array(responses).to_string())
            };
        }
        self.handle_message(&message).map(|value| value.to_string())
    }
}

fn tool_error(response: &Value) -> Value {
    json!({
        "content": [{"type": "text", "text": response.to_string()}],
        "isError": true,
    })
}

fn diagnostics_secrets() -> Vec<String> {
    let mut secrets = Vec::new();
    for key in [
        "YANSHI_API_KEY",
        "YANSHI_TOKEN",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
    ] {
        if let Ok(value) = std::env::var(key) {
            if value.len() >= 4 {
                secrets.push(value);
            }
        }
    }
    secrets
}

/// 把工具返回的 JSON 包装成 MCP `tools/call` 结果。
pub fn tool_result(value: Value, inline_images: bool) -> Value {
    let is_error = value.get("ok").and_then(Value::as_bool) == Some(false);
    let mut content = Vec::new();
    let mut text_value = value.clone();
    if inline_images {
        let image = text_value.get("image").cloned().or_else(|| {
            text_value
                .get("preview")
                .and_then(|preview| preview.get("image"))
                .cloned()
        });
        if let Some(image) = image {
            let data = image
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mime = image
                .get("mime_type")
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            if !data.is_empty() {
                content.push(json!({"type": "image", "data": data, "mimeType": mime}));
            }
            if let Value::Object(map) = &mut text_value {
                map.remove("image");
            }
        }
        if content.is_empty() {
            const MAX_ITEM_IMAGES: usize = 8;
            for item in text_value
                .get("swatches")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .take(MAX_ITEM_IMAGES)
            {
                let Some(image) = item.get("image") else {
                    continue;
                };
                let data = image
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if data.is_empty() {
                    continue;
                }
                let mime = image
                    .get("mime_type")
                    .and_then(Value::as_str)
                    .unwrap_or("image/png");
                content.push(json!({"type": "image", "data": data, "mimeType": mime}));
            }
            if !content.is_empty() {
                if let Some(list) = text_value.get_mut("swatches").and_then(Value::as_array_mut) {
                    for item in list.iter_mut() {
                        if let Value::Object(map) = item {
                            map.remove("image");
                        }
                    }
                }
                if let Value::Object(map) = &mut text_value {
                    map.insert(
                        "inline_images".to_owned(),
                        json!({"count": content.len(), "max": MAX_ITEM_IMAGES}),
                    );
                }
            }
        }
    }
    if let Some(archive) = text_value
        .get("archive_base64")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        if !archive.is_empty() {
            content.push(json!({
                "type": "resource",
                "resource": {
                    "uri": "yanshi://diagnostics/latest.zip",
                    "mimeType": "application/zip",
                    "blob": archive,
                },
            }));
            if let Value::Object(map) = &mut text_value {
                map.remove("archive_base64");
                map.insert(
                    "archive_transport".to_owned(),
                    json!("MCP resource 内容块（mimeType=application/zip，blob=base64 zip 的全部字节）"),
                );
            }
        }
    }
    content.insert(0, json!({"type": "text", "text": text_value.to_string()}));
    let mut result = json!({"content": content, "isError": is_error});
    if is_error {
        result["structuredContent"] = text_value;
    }
    result
}

#[cfg(unix)]
fn spawn_parent_watchdog() {
    let parent = std::os::unix::process::parent_id();
    let spawned = std::thread::Builder::new()
        .name("yanshi-mcp-parent-watchdog".to_owned())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if std::os::unix::process::parent_id() != parent {
                eprintln!("yanshi-mcp: 父进程（pid {parent}）已退出，子进程随之退出");
                std::process::exit(0);
            }
        });
    if let Err(error) = spawned {
        eprintln!("yanshi-mcp: 父进程看门线程起不来（{error}）⇒ 父死检测不可用");
    }
}

fn top_level_request_id(prefix: &[u8]) -> Option<Value> {
    fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    }
    fn string_span(bytes: &[u8], mut i: usize) -> Option<(usize, usize, usize)> {
        if bytes.get(i) != Some(&b'"') {
            return None;
        }
        let start = i + 1;
        i = start;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => return Some((start, i, i + 1)),
                b'\\' => {
                    i += 2;
                    if i > bytes.len() {
                        return None;
                    }
                }
                c if c < 0x20 => return None,
                _ => i += 1,
            }
        }
        None
    }
    fn unescape(span: &[u8]) -> Option<String> {
        let mut out: Vec<u8> = Vec::new();
        let mut i = 0usize;
        while i < span.len() {
            if span[i] != b'\\' {
                out.push(span[i]);
                i += 1;
                continue;
            }
            i += 1;
            match span.get(i)? {
                b'"' => out.push(b'"'),
                b'\\' => out.push(b'\\'),
                b'/' => out.push(b'/'),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0C),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'u' => {
                    if i + 4 >= span.len() {
                        return None;
                    }
                    let hex = std::str::from_utf8(&span[i + 1..i + 5]).ok()?;
                    let cp = u32::from_str_radix(hex, 16).ok()?;
                    let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    i += 4;
                }
                _ => return None,
            }
            i += 1;
        }
        String::from_utf8(out).ok()
    }
    fn skip_value(bytes: &[u8], mut i: usize) -> Option<usize> {
        i = skip_ws(bytes, i);
        match bytes.get(i)? {
            b'"' => string_span(bytes, i).map(|(_, _, next)| next),
            b'{' | b'[' => {
                let open = bytes[i];
                let close = if open == b'{' { b'}' } else { b']' };
                let mut depth = 0i32;
                let mut j = i;
                while j < bytes.len() {
                    match bytes[j] {
                        b'"' => {
                            let (_, _, next) = string_span(bytes, j)?;
                            j = next;
                        }
                        b if b == open => {
                            depth += 1;
                            j += 1;
                        }
                        b if b == close => {
                            depth -= 1;
                            j += 1;
                            if depth == 0 {
                                return Some(j);
                            }
                        }
                        _ => j += 1,
                    }
                }
                None
            }
            _ => {
                let mut j = i;
                while j < bytes.len()
                    && !matches!(bytes[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
                {
                    j += 1;
                }
                if j == i {
                    None
                } else {
                    Some(j)
                }
            }
        }
    }
    fn parse_id_value(bytes: &[u8], i: usize) -> Option<Value> {
        match bytes.get(i)? {
            b'"' => {
                let (s, e, _) = string_span(bytes, i)?;
                Some(Value::String(unescape(&bytes[s..e])?))
            }
            b'-' | b'0'..=b'9' => {
                let mut j = i;
                let mut neg = false;
                if bytes[j] == b'-' {
                    neg = true;
                    j += 1;
                }
                let mut val: i64 = 0;
                let mut any = false;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    any = true;
                    val = val.checked_mul(10)?.checked_add((bytes[j] - b'0') as i64)?;
                    j += 1;
                }
                if !any {
                    return None;
                }
                if matches!(bytes.get(j), Some(b'.') | Some(b'e') | Some(b'E')) {
                    return None;
                }
                Some(Value::Number((if neg { -val } else { val }).into()))
            }
            _ => None,
        }
    }
    let mut i = skip_ws(prefix, 0);
    if prefix.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    loop {
        i = skip_ws(prefix, i);
        match prefix.get(i)? {
            b'}' => return None,
            b'"' => {
                let (ks, ke, next) = string_span(prefix, i)?;
                let is_id = &prefix[ks..ke] == b"id";
                i = skip_ws(prefix, next);
                if prefix.get(i).copied()? != b':' {
                    return None;
                }
                i = skip_ws(prefix, i + 1);
                if is_id {
                    return parse_id_value(prefix, i);
                }
                i = skip_value(prefix, i)?;
            }
            b',' => i += 1,
            _ => return None,
        }
    }
}

/// 跑 stdio 循环：逐行读 JSON-RPC，逐行写响应。
pub fn serve<R: Read, W: Write>(
    reader: R,
    mut writer: W,
    options: McpOptions,
) -> std::io::Result<()> {
    #[cfg(unix)]
    spawn_parent_watchdog();
    let watch_on = options.watch;
    let watch_root = options.root.clone();
    let watch_doc = options.doc_id.clone();
    let mut server = Server::new(options).map_err(std::io::Error::other)?;
    let mut follower: Option<yanshi_core::watch::TailFollower> = None;
    if watch_on {
        if let Some(root) = watch_root.clone() {
            let log = root
                .join("docs")
                .join(watch_doc.clone())
                .join("atoms.jsonl");
            follower = Some(yanshi_core::watch::TailFollower::new(&log));
        }
    }
    let mut reader = BufReader::new(reader);
    loop {
        let mut bytes: Vec<u8> = Vec::new();
        let mut over_limit = false;
        let mut discarded: usize = 0;
        loop {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                break;
            }
            if over_limit {
                if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
                    discarded += pos + 1;
                    reader.consume(pos + 1);
                    if discarded > MAX_STDIO_DISCARD_BYTES {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!(
                                "MCP 输入行超过 {MAX_STDIO_LINE_BYTES} 字节上限且随后 {MAX_STDIO_DISCARD_BYTES} 字节内无行尾 ⇒ 拒绝继续读（否则一行就能把内存吃光）"
                            ),
                        ));
                    }
                    break;
                }
                discarded += available.len();
                let consumed = available.len();
                reader.consume(consumed);
                if discarded > MAX_STDIO_DISCARD_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!(
                            "MCP 输入行超过 {MAX_STDIO_LINE_BYTES} 字节上限且随后 {MAX_STDIO_DISCARD_BYTES} 字节内无行尾 ⇒ 拒绝继续读（否则一行就能把内存吃光）"
                        ),
                    ));
                }
                continue;
            }
            if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
                let take = pos + 1;
                let room = MAX_STDIO_LINE_BYTES.saturating_sub(bytes.len());
                if take > room {
                    bytes.extend_from_slice(&available[..room.min(available.len())]);
                    discarded = take - room;
                    over_limit = true;
                    reader.consume(take);
                    if discarded > MAX_STDIO_DISCARD_BYTES {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!(
                                "MCP 输入行超过 {MAX_STDIO_LINE_BYTES} 字节上限且随后 {MAX_STDIO_DISCARD_BYTES} 字节内无行尾 ⇒ 拒绝继续读（否则一行就能把内存吃光）"
                            ),
                        ));
                    }
                } else {
                    bytes.extend_from_slice(&available[..take]);
                    reader.consume(take);
                }
                break;
            }
            let room = MAX_STDIO_LINE_BYTES.saturating_sub(bytes.len());
            if available.len() > room {
                bytes.extend_from_slice(&available[..room]);
                discarded = available.len() - room;
                over_limit = true;
                let consumed = available.len();
                reader.consume(consumed);
                if discarded > MAX_STDIO_DISCARD_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!(
                            "MCP 输入行超过 {MAX_STDIO_LINE_BYTES} 字节上限且随后 {MAX_STDIO_DISCARD_BYTES} 字节内无行尾 ⇒ 拒绝继续读（否则一行就能把内存吃光）"
                        ),
                    ));
                }
                continue;
            }
            bytes.extend_from_slice(available);
            let consumed = available.len();
            reader.consume(consumed);
        }
        if bytes.is_empty() && !over_limit {
            break;
        }
        if over_limit {
            let reply_id = top_level_request_id(&bytes).unwrap_or(Value::Null);
            let response = json!({
                "jsonrpc": "2.0",
                "id": reply_id,
                "error": {
                    "code": error_code::INVALID_REQUEST,
                    "message": format!(
                        "MCP 输入行超过 {MAX_STDIO_LINE_BYTES} 字节上限，该行已被丢弃，未落下任何原子；请拆成更小的 batch 后重发"
                    ),
                },
            });
            writeln!(writer, "{response}")?;
            writer.flush()?;
            continue;
        }
        let line = String::from_utf8_lossy(&bytes).into_owned();
        if let Some(tail) = follower.as_mut() {
            if let Ok(polled) = tail.poll() {
                if !polled.atoms.is_empty() || polled.skipped > 0 {
                    let doc_id = watch_doc.clone();
                    if let Err(error) = server.workspace_mut().reload_document(&doc_id) {
                        eprintln!("yanshi-mcp --watch: 重载 {doc_id} 失败: {error}");
                    }
                }
            }
        }
        if let Some(response) = server.handle_line(&line) {
            writeln!(writer, "{response}")?;
            writer.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
