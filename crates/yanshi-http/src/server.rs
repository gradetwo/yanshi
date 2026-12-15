//! HTTP 路由与 WebSocket 会话（设计文档 3 章协议、6.8 广播、10 章工具、12.7 鉴权）。

use std::collections::BTreeMap;
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use yanshi_core::{Bbox, ErrorCode, ErrorContext, Seq, YanshiError};
use yanshi_server::broadcast::PushChannel;
use yanshi_server::token::{Role, TransportKind};
use yanshi_server::tools::{Profile, ToolContext, ToolRegistry, ToolsListQuery};
use yanshi_server::{DocumentSettings, NewDocument, Workspace};

use crate::http::{Request, Response};
use crate::viewer;
use crate::ws::{accept_key, is_valid_client_key, read_message, write_frame, Frame, OpCode};

static GPU_MODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

type BlobRootsCache = std::collections::HashMap<
    String,
    (u64, Arc<std::collections::BTreeSet<yanshi_core::BlobHash>>),
>;

struct DerivedBlobsCache {
    map: std::collections::HashMap<String, String>,
    order: std::collections::VecDeque<String>,
}

static CACHE_BUST: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn cache_bust_suffix() -> String {
    match CACHE_BUST.get() {
        None => String::new(),
        Some(token) if token.is_empty() => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("-bust{now}")
        }
        Some(token) => format!("-bust{token}"),
    }
}

/// HTTP 服务选项。
#[derive(Debug, Clone)]
pub struct HttpOptions {
    /// 监听地址（`127.0.0.1:0` 表示随机端口，测试用）。
    pub bind: String,
    /// 持久化根目录。
    pub root: Option<PathBuf>,
    /// 默认文档 id。
    pub doc_id: String,
    /// 自动创建文档的尺寸。
    pub width: u32,
    /// 高。
    pub height: u32,
    /// 启用的工具组。
    pub profiles: Vec<Profile>,
    /// 并发连接上限。
    pub max_connections: usize,
    /// WebSocket 推送轮询间隔（毫秒）。
    pub push_interval_ms: u64,
    /// **★ 是否监视 `--root/docs/*/atoms.jsonl`（`--watch`，默认 false ✗）★**
    pub watch: bool,
    /// 是否在工具响应里把 `yanshi://blob/<hash>` 改写成可直接访问的 URL。
    pub rewrite_blob_urls: bool,
    /// WASM 计算内核产物目录（`/wasm/*` 从这里取；`None` 表示不提供）。
    pub wasm_dir: Option<PathBuf>,
    /// 品牌资源目录（`/brand/*` 与 `/favicon.*` 从这里取；`None` 表示不提供）。
    pub brand_dir: Option<PathBuf>,
    /// 介质插件目录（设计 11.1）：`GET /mediums/{file}` ✓。
    pub medium_dir: Option<PathBuf>,
    /// **随发行包发布的资产根目录** ✓（仓库里是 `assets/` ✓；包内是 `share/yanshi` ✓）。
    pub assets_dir: Option<PathBuf>,
    /// **这条路径是不是用户真的给过的** ✓（`--assets-dir` / `YANSHI_ASSETS_DIR` ✓，不是缺省 `"assets"` ✓）：
    pub assets_dir_explicit: bool,
    /// **★ 导出静态页 ✓ ★**（第 636 轮 ✓；**部署矩阵 §14.18 ✓**）：**给了路径 ⇒ 把
    pub cache_bust: Option<String>,
    /// **把 `viewer::page_with_read_tools()` 生成的那一份 HTML 写进文件并退出** ✓
    pub export_viewer_html: Option<std::path::PathBuf>,
    /// 只读模式：不抢 `--root` 写锁，拒绝一切写操作，可与 `yanshi-mcp` 共享同一 `--root`（配合 `--watch` 实时观看）。
    pub read_only: bool,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8080".to_owned(),
            root: None,
            doc_id: "default".to_owned(),
            width: 1024,
            height: 1024,
            profiles: Profile::DEFAULT.to_vec(),
            max_connections: 64,
            push_interval_ms: 25,
            watch: false,
            rewrite_blob_urls: true,
            // 默认指向仓库内 `wasm-bindgen --target web` 的输出目录（相对当前工作目录）。
            wasm_dir: Some(PathBuf::from("crates/yanshi-wasm/pkg")),
            brand_dir: Some(PathBuf::from("assets/brand")),
            medium_dir: Some(PathBuf::from("assets/mediums")),
            assets_dir: Some(PathBuf::from("assets")),
            assets_dir_explicit: false,
            cache_bust: None,
            export_viewer_html: None,
            read_only: false,
        }
    }
}

impl HttpOptions {
    /// 解析命令行参数。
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
            let mut value_of = |name: &str| -> Result<String, String> {
                iter.next()
                    .map(|value| value.as_ref().to_owned())
                    .ok_or_else(|| format!("{name} 需要一个取值"))
            };
            match arg {
                "--bind" => options.bind = value_of("--bind")?,
                "--wasm-dir" => options.wasm_dir = Some(value_of("--wasm-dir")?.into()),
                "--no-wasm" => options.wasm_dir = None,
                "--brand-dir" => options.brand_dir = Some(value_of("--brand-dir")?.into()),
                "--medium-dir" => options.medium_dir = Some(value_of("--medium-dir")?.into()),
                "--assets-dir" => {
                    options.assets_dir = Some(value_of("--assets-dir")?.into());
                    options.assets_dir_explicit = true;
                    assets_dir_from_cli = true;
                }
                "--no-assets" => {
                    options.assets_dir = None;
                    options.assets_dir_explicit = true;
                    assets_dir_from_cli = true;
                }
                "--no-mediums" => options.medium_dir = None,
                "--no-brand" => options.brand_dir = None,
                "--root" => options.root = Some(value_of("--root")?.into()),
                "--export-viewer-html" => {
                    options.export_viewer_html = Some(value_of("--export-viewer-html")?.into());
                }
                "--cache-bust" => {
                    options.cache_bust = Some(String::new()); // 空串 ⇒ 启动时补时间戳
                }
                other if other.starts_with("--cache-bust=") => {
                    options.cache_bust = Some(other["--cache-bust=".len()..].to_owned());
                }
                "--gpu" => {
                    let mode = value_of("--gpu")?;
                    if !matches!(mode.as_str(), "auto" | "on" | "off") {
                        return Err(format!("--gpu 只接受 auto／on／off（收到 {mode}）"));
                    }
                    yanshi_render::set_gpu_disabled(mode == "off");
                    let _ = GPU_MODE.set(mode);
                }
                "--doc" => options.doc_id = value_of("--doc")?,
                "--watch" => options.watch = true,
                "--read-only" => options.read_only = true,
                "--width" => {
                    options.width = value_of("--width")?
                        .parse()
                        .map_err(|_| "--width 必须是整数".to_owned())?
                }
                "--height" => {
                    options.height = value_of("--height")?
                        .parse()
                        .map_err(|_| "--height 必须是整数".to_owned())?
                }
                "--profile" | "--profiles" => {
                    let list = value_of("--profile")?;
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
                other => return Err(format!("未知参数 {other}")),
            }
        }
        if let Some(path) = options.export_viewer_html.as_ref() {
            std::fs::write(path, crate::viewer::page_with_read_tools())
                .map_err(|error| format!("写静态页失败 {path:?}：{error}"))?;
            std::process::exit(0);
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
        "yanshi-serve —— 偃师 Yanshi 零依赖 HTTP/WebSocket 服务端\n\
         \n\
         用法：yanshi-serve [选项]\n\
         \n\
         选项：\n\
           --bind <addr>               监听地址（缺省 127.0.0.1:8080）\n\
           --root <dir>                持久化根目录（缺省纯内存）\n\
           --read-only                 只读模式：不抢 --root 写锁，拒绝写入操作；配合 --watch 可与 yanshi-mcp 共享同一 --root\n\
           --doc <id>                  默认文档 id（缺省 default）\n\
           --watch                     监视 --root/docs/*/atoms.jsonl；别的进程追加的原子也推给 WS 客户端\n\
                                       （缺省关；增量解析，冲突最后写赢；不监视 blob）\n\
           --width <n>                 自动创建文档的宽（缺省 1024）\n\
           --height <n>                自动创建文档的高（缺省 1024）\n\
           --profile <list>            启用工具组，逗号分隔，可选：all,core,history,changeset,retouch,semantic,conflict,annotation,collab,structure,oil,watercolor,sketch,ink,pastel,photo,svg,study\n\
                                       （缺省 = default 常用集：core,history,changeset,retouch,annotation,collab,conflict,structure,photo）\n\
           --gpu <auto|on|off>         GPU 渲染后端模式（缺省 auto）\n\
           --wasm-dir <dir>            WASM 计算内核产物目录（缺省 crates/yanshi-wasm/pkg）\n\
           --no-wasm                   不提供浏览器端 WASM 计算内核（查看器退化为服务端渲染）\n\
           --assets-dir <dir>          资产目录（缺省 assets；也可设 YANSHI_ASSETS_DIR；--no-assets 禁用）\n\
           --medium-dir <dir>          介质插件目录（缺省 assets/mediums；发布包在 share/yanshi/mediums；--no-mediums 禁用）\n\
           --brand-dir <dir>           品牌资源目录（缺省 assets/brand；--no-brand 禁用）\n\
           --export-viewer-html <path> 导出离线单页查看器 HTML 并退出\n\
           --cache-bust[=<token>]      附唯一后缀到 SW 缓存名以强制客户端更新外壳（需用等号传值：--cache-bust=abc）\n\
           --version                   显示版本与构建信息\n\
           --help                      显示帮助\n\
         \n\
         环境变量：\n\
           YANSHI_API_KEY              对外绑定或签发 owner 令牌时的共享密钥（经 X-Yanshi-Key 头传入）\n\
           YANSHI_EXPORT_DIR           覆盖默认导出目录（缺省 <root>/exports 或 ./exports）\n\
           YANSHI_FSYNC                设为 1 开启日志每次落盘 fsync（缺省关闭）\n\
           YANSHI_MAX_UPLOAD_BYTES     工具导入/工程包体积上限（缺省 256 MiB；HTTP 请求体上限 32 MiB）\n\
           YANSHI_WS_IDLE_TIMEOUT_SECS WebSocket 空闲读超时秒数（缺省 300）\n\
           YANSHI_DOC_MEMORY_BUDGET_MB 文档内存预算 MB（缺省 2048）\n\
           YANSHI_BELOW_SIG_GROUPS     below 合成缓存组数（缺省 2）\n\
         \n\
         打开 http://127.0.0.1:8080/ 使用 Web 查看器（URL 中的 token 即文档 capability）。\n"
    }
}

/// 共享服务状态。
pub struct ServerState {
    /// 工作区。
    pub workspace: RwLock<Workspace>,
    /// **在飞变更操作登记表** ✓（外部测试报告 P1）。
    pub inflight: Arc<yanshi_server::InflightRegistry>,
    /// 工具注册表。
    pub registry: ToolRegistry,
    /// 选项。
    pub options: HttpOptions,
    /// 启动时间。
    pub started_at: i64,
    /// 已处理请求数。
    pub requests: AtomicU64,
    /// 当前连接数。
    pub connections: AtomicUsize,
    /// 关闭标志。
    pub shutdown: AtomicBool,
    /// **blob 引用集缓存**的类型别名 ✓（审计 P1 存量 5.5）：
    pub blob_roots_cache: Mutex<BlobRootsCache>,
    /// **派生 blob 登记表** ✓（审计 P1 存量 5.5）：`hash ⇒ 产出它的文档`（FIFO 淘汰，不整表清空）。
    derived_blobs: Mutex<DerivedBlobsCache>,
}

impl std::fmt::Debug for ServerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerState")
            .field(
                "documents",
                &self.workspace.read().map(|w| w.len()).unwrap_or(0),
            )
            .field("requests", &self.requests.load(Ordering::Relaxed))
            .finish()
    }
}

impl ServerState {
    /// **blob 是否被指定文档的日志引用** ✓（审计 P1 存量 5.5；调用方必须持工作区锁 ✓）。
    fn blob_referenced(
        &self,
        workspace: &Workspace,
        doc_id: &str,
        hash: &yanshi_core::BlobHash,
    ) -> bool {
        let Some(document) = workspace.document(doc_id) else {
            return false;
        };
        let head_seq = document.head_seq();
        if let Ok(mut cache) = self.blob_roots_cache.lock() {
            if let Some((cached_seq, roots)) = cache.get_mut(doc_id) {
                if *cached_seq == head_seq {
                    return roots.contains(hash);
                }
                if head_seq > *cached_seq {
                    let set = Arc::make_mut(roots);
                    document.log().collect_blob_roots_since(*cached_seq, set);
                    *cached_seq = head_seq;
                    return set.contains(hash);
                }
            }
            let roots = Arc::new(document.log().blob_roots());
            if cache.len() >= 64 {
                if let Some(evict_key) = cache.keys().next().cloned() {
                    cache.remove(&evict_key);
                }
            }
            let found = roots.contains(hash);
            cache.insert(doc_id.to_owned(), (head_seq, roots));
            return found;
        }
        document.log().blob_roots().contains(hash)
    }

    /// **登记工具响应里的派生 blob** ✓（审计 P1 存量 5.5 的派生产物通道 ✓）。
    fn record_derived_blobs(&self, value: &Value, doc_id: &str) {
        let mut hashes = Vec::new();
        collect_blob_hashes(value, &mut hashes);
        for hash in hashes {
            self.record_derived_hash(&hash, doc_id);
        }
    }

    /// **登记单个派生 blob** ✓（`blob_upload`／[`Self::record_derived_blobs`] 共用 ✓）。
    fn record_derived_hash(&self, hash_hex: &str, doc_id: &str) {
        if let Ok(mut registry) = self.derived_blobs.lock() {
            let key = hash_hex.to_ascii_lowercase();
            if let Some(existing) = registry.map.get_mut(&key) {
                *existing = doc_id.to_owned();
                return;
            }
            while registry.map.len() >= 4096 {
                if let Some(oldest) = registry.order.pop_front() {
                    registry.map.remove(&oldest);
                } else {
                    registry.map.clear();
                    break;
                }
            }
            registry.order.push_back(key.clone());
            registry.map.insert(key, doc_id.to_owned());
        }
    }

    /// **hash 是否是 `doc_id` 当场产出的派生 blob** ✓（与 [`Self::record_derived_blobs`] 配对 ✓）。
    fn derived_for_doc(&self, hash_hex: &str, doc_id: &str) -> bool {
        self.derived_blobs
            .lock()
            .map(|registry| {
                registry
                    .map
                    .get(&hash_hex.to_ascii_lowercase())
                    .map(|produced_by| produced_by == doc_id)
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }
}

fn collect_blob_hashes(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            if let Some(rest) = text.strip_prefix("/api/blob/") {
                let hash = rest.split(['?', '&']).next().unwrap_or("");
                if !hash.is_empty() {
                    out.push(hash.to_owned());
                }
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                if key == "blob_hash" {
                    if let Some(hash) = item.as_str() {
                        if !hash.is_empty() {
                            out.push(hash.to_owned());
                        }
                    }
                } else {
                    collect_blob_hashes(item, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_blob_hashes(item, out)),
        _ => {}
    }
}

/// 已启动的服务句柄。
pub struct ServerHandle {
    /// 实际监听地址。
    pub addr: SocketAddr,
    state: Arc<ServerState>,
    accept_thread: Option<thread::JoinHandle<()>>,
}

impl ServerHandle {
    /// 基址（如 `http://127.0.0.1:8080`）。
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// 共享状态（测试可直接读写工作区）。
    pub fn state(&self) -> Arc<ServerState> {
        Arc::clone(&self.state)
    }

    /// 已处理请求数。
    pub fn requests(&self) -> u64 {
        self.state.requests.load(Ordering::Relaxed)
    }

    /// 关闭：置标志并唤醒 accept 循环。
    pub fn shutdown(mut self) {
        self.state.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.state.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

/// **构建标识** ✓ —— 版本 + commit + 构建时间 ✓（由 `build.rs` 编进来 ✓，取不到就是 `unknown` ✓）。
pub fn build_identity() -> String {
    format!(
        "yanshi {} (commit {}, built {})",
        env!("CARGO_PKG_VERSION"),
        option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
        option_env!("YANSHI_BUILD_TIME").unwrap_or("unknown"),
    )
}

/// **简短标识** ✓（界面/日志里用 ✓）：`0.1.0+abc1234` ✓。
pub fn build_short() -> String {
    format!(
        "{}+{}",
        env!("CARGO_PKG_VERSION"),
        option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
    )
}

/// 启动服务（`bind` 支持端口 0，便于测试）。
pub fn serve(mut options: HttpOptions) -> std::io::Result<ServerHandle> {
    if let Some(token) = options.cache_bust.clone() {
        let _ = CACHE_BUST.set(token);
    }
    let settings = DocumentSettings::default();
    let (assets_resolved, assets_note) = yanshi_server::service::resolve_assets_dir(
        options.assets_dir.clone(),
        options.assets_dir_explicit,
    );
    yanshi_server::diagnostics::log_line(format!("  {assets_note}"));
    if options.assets_dir.is_some() && assets_resolved.is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            assets_note,
        ));
    }
    if options.assets_dir.is_some() {
        options.assets_dir = assets_resolved.clone();
    }
    let defaults = HttpOptions::default();
    for (dir, sub, default) in [
        (&mut options.brand_dir, "brand", defaults.brand_dir.clone()),
        (
            &mut options.medium_dir,
            "mediums",
            defaults.medium_dir.clone(),
        ),
    ] {
        if dir.as_ref() == default.as_ref() {
            *dir = assets_resolved.as_ref().map(|root| root.join(sub));
        }
    }
    let workspace = match &options.root {
        Some(root) if options.read_only => {
            Workspace::with_read_only_file_store(root.clone(), settings.clone()).map_err(|err| {
                std::io::Error::other(format!("yanshi-serve 只读打开 --root 失败：{err}"))
            })?
        }
        Some(root) => match Workspace::with_file_store(root.clone(), settings.clone()) {
            Ok(workspace) => workspace,
            Err(err) if err.code == yanshi_core::ErrorCode::Conflict => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::ResourceBusy,
                    format!(
                        "yanshi-serve 启动失败：{err}；若要与 yanshi-mcp 并行观看同一 --root，请加上 --read-only --watch"
                    ),
                ));
            }
            Err(err) => {
                return Err(std::io::Error::other(format!(
                    "yanshi-serve 初始化持久化根目录 {} 失败（拒绝静默回退到内存）：{err}",
                    root.display()
                )));
            }
        },
        None => Workspace::in_memory(settings),
    }
    .with_assets_dir(assets_resolved);
    yanshi_server::diagnostics::log_line(format!(
        "yanshi-serve 启动：{}｜bind={}｜root={}｜profiles={:?}｜assets_dir={:?}",
        build_identity(),
        options.bind,
        options
            .root
            .as_ref()
            .map(|root| root.display().to_string())
            .unwrap_or_else(|| "<内存>".to_owned()),
        options
            .profiles
            .iter()
            .map(|profile| profile.as_str())
            .collect::<Vec<_>>(),
        options.assets_dir,
    ));
    let registry = ToolRegistry::with_profiles(&options.profiles);
    let inflight = Arc::clone(workspace.inflight());
    let state = Arc::new(ServerState {
        workspace: RwLock::new(workspace),
        inflight,
        registry,
        options: options.clone(),
        started_at: yanshi_core::now_ms(),
        requests: AtomicU64::new(0),
        connections: AtomicUsize::new(0),
        shutdown: AtomicBool::new(false),
        blob_roots_cache: Mutex::new(std::collections::HashMap::new()),
        derived_blobs: Mutex::new(DerivedBlobsCache {
            map: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
        }),
    });

    let listener = TcpListener::bind(&options.bind)?;
    let addr = listener.local_addr()?;
    listener.set_nonblocking(false)?;

    let accept_state = Arc::clone(&state);
    let accept_thread = thread::spawn(move || {
        for incoming in listener.incoming() {
            if accept_state.shutdown.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = incoming else { continue };
            let admitted = loop {
                let current = accept_state.connections.load(Ordering::SeqCst);
                if current >= accept_state.options.max_connections {
                    break false;
                }
                if accept_state
                    .connections
                    .compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    break true;
                }
            };
            if !admitted {
                let mut stream = stream;
                stream
                    .set_write_timeout(Some(std::time::Duration::from_secs(10)))
                    .ok();
                let response = Response::from_error(&YanshiError::new(
                    ErrorCode::ResourceExhausted,
                    ErrorContext::detail("并发连接数已达上限"),
                ));
                let _ = response.write(&mut stream, false);
                continue;
            }
            let state = Arc::clone(&accept_state);
            thread::spawn(move || {
                let _ = handle_connection(state.clone(), stream);
                state.connections.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });

    Ok(ServerHandle {
        addr,
        state,
        accept_thread: Some(accept_thread),
    })
}

fn handle_connection(state: Arc<ServerState>, stream: TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true).ok();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .ok();
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(10)))
        .ok();
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    loop {
        let Some(request) = Request::read(&mut reader)? else {
            return Ok(());
        };
        state.requests.fetch_add(1, Ordering::Relaxed);
        if request.is_websocket_upgrade() {
            let idle_secs = std::env::var("YANSHI_WS_IDLE_TIMEOUT_SECS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v > 0)
                .unwrap_or(300);
            writer
                .set_read_timeout(Some(std::time::Duration::from_secs(idle_secs)))
                .ok();
            return handle_websocket(state, request, writer, reader);
        }
        let keep_alive = !request
            .header("connection")
            .map(|value| value.eq_ignore_ascii_case("close"))
            .unwrap_or(false);
        let is_head = request.method == yanshi_http_method_head();
        let response = if is_head {
            let mut get_like = request.clone();
            get_like.method = yanshi_http_method_get();
            route(&state, &get_like)
        } else {
            route(&state, &request)
        };
        let response = response.maybe_gzip(request.header("accept-encoding"));
        if is_head {
            response.write_head(&mut writer, keep_alive)?;
        } else {
            response.write(&mut writer, keep_alive)?;
        }
        if !keep_alive {
            return Ok(());
        }
    }
}

fn yanshi_http_method_head() -> crate::http::Method {
    crate::http::Method::Head
}

fn yanshi_http_method_get() -> crate::http::Method {
    crate::http::Method::Get
}

fn decode_asset_segment(file: &str) -> String {
    crate::http::percent_decode_path(file)
}

/// 路由（`Request` → `Response`）。
pub fn route(state: &ServerState, request: &Request) -> Response {
    let mut response = route_inner(state, request);
    if request.path.starts_with("/api/")
        && !response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("cache-control"))
    {
        response = response.with_header("Cache-Control", "no-store");
    }
    response
}

fn route_inner(state: &ServerState, request: &Request) -> Response {
    let trimmed = request.path.trim_end_matches('/');
    let path = if trimmed.is_empty() { "/" } else { trimmed };
    let method = request.method.as_str();

    if path == "/health" {
        return match method {
            "GET" => health(state, request),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/api/effects" {
        if method != "GET" {
            return method_not_allowed(request, "GET");
        }
        return Response::json(
            200,
            &json!({
                "adjustments": yanshi_render::filter::ADJUSTMENT_NAMES,
                "filters": yanshi_render::filter::FILTER_NAMES,
            }),
        )
        .with_header("Cache-Control", "no-cache");
    }
    if path == "/" {
        return match method {
            "GET" => Response::html(viewer::page_with_read_tools())
                .with_header("Cache-Control", "no-cache"),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/api/documents" {
        return match method {
            "GET" => list_documents(state, request),
            "POST" => create_document(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    if path == "/api/documents/import" {
        return match method {
            "POST" => import_document(state, request),
            _ => method_not_allowed(request, "POST"),
        };
    }
    if path == "/api/tools" {
        return match method {
            "GET" => match tools_list_query(request) {
                Ok(query) => Response::json(200, &state.registry.tools_list_filtered(&query)),
                Err(response) => response,
            },
            "POST" => tool_route(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    if path == "/api/diagnostics" {
        return match method {
            "GET" => diagnostics_route(state, request),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/api/blob" {
        return match method {
            "GET" => blob_route(state, request),
            "POST" => blob_upload(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    if path == "/api/atoms" {
        return match method {
            "POST" => atom_submit(state, request),
            "GET" => atom_list(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    if path == "/assets-index.json" {
        return match method {
            "GET" => assets_index(state),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/wasm/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => wasm_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/samples/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => sample_asset(&file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/palettes/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => palette_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/textures/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => texture_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/showcase/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => showcase_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/fonts/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => font_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/mediums/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => medium_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/brush-previews/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => brush_preview_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/brushes/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => brush_text_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(file) = path.strip_prefix("/brand/") {
        let file = decode_asset_segment(file);
        return match method {
            "GET" => brand_asset(state, &file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/service-worker.js" {
        return match method {
            "GET" => {
                let suffix = cache_bust_suffix();
                let body = if suffix.is_empty() {
                    static CACHED_SW: std::sync::OnceLock<String> = std::sync::OnceLock::new();
                    CACHED_SW
                        .get_or_init(|| SERVICE_WORKER_JS.replace("__BUILD_ID__", BUILD_ID))
                        .clone()
                } else {
                    let build_id = format!("{BUILD_ID}{suffix}");
                    SERVICE_WORKER_JS.replace("__BUILD_ID__", &build_id)
                };
                Response::bytes(200, "text/javascript; charset=utf-8", body.into_bytes())
                    .with_header("Cache-Control", "no-cache")
            }
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/viewer.css" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/css; charset=utf-8",
                viewer::stylesheet().as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/viewer-app.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                viewer::app_script().as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/i18n.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                viewer::i18n_script().as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/mp4-lite.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                viewer::mp4_script().as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/webm-lite.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                viewer::webm_script().as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/timelapse-local.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                viewer::timelapse_script().as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/api-local.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                include_str!("../assets/api-local.js").as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/store.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                include_str!("../assets/store.js").as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/brush-local.js" {
        return match method {
            "GET" => Response::bytes(
                200,
                "text/javascript; charset=utf-8",
                include_str!("../assets/brush-local.js").as_bytes().to_vec(),
            ),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/manifest.webmanifest" {
        return match method {
            "GET" => Response::bytes(
                200,
                "application/manifest+json",
                WEB_MANIFEST_JSON.as_bytes().to_vec(),
            )
            .with_header("Cache-Control", "public, max-age=3600"),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/favicon.svg" || path == "/favicon.png" || path == "/favicon.ico" {
        let file = match path {
            "/favicon.svg" => "svg/icon-light.svg",
            "/favicon.png" => "png/favicon-32.png",
            _ => "png/favicon.ico",
        };
        return match method {
            "GET" => brand_asset(state, file),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(id) = path.strip_prefix("/api/documents/") {
        if let Some(id) = id.strip_suffix("/close") {
            return match method {
                "POST" => close_document(state, request, id),
                _ => method_not_allowed(request, "POST"),
            };
        }
        return match method {
            "GET" => document_summary(state, request, id),
            "DELETE" => delete_document(state, request, id),
            _ => method_not_allowed(request, "GET, DELETE"),
        };
    }
    if let Some(hash) = path.strip_prefix("/api/blob/") {
        return match method {
            "GET" => blob_by_hash(state, request, hash),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if let Some(name) = path.strip_prefix("/api/tools/") {
        return match method {
            "POST" => tool_call(state, request, name),
            "GET" => tool_detail(state, name),
            _ => method_not_allowed(request, "POST, GET"),
        };
    }
    if path == "/ws" {
        return Response::from_error(&YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("请使用 ws:// 与 Upgrade: websocket 连接 /ws"),
        ));
    }
    crate::http::not_found(format!("未知路由 {} {path}", method))
}

fn health(state: &ServerState, request: &Request) -> Response {
    if !health_detail_allowed(
        &state.options.bind,
        expected_api_key().as_deref(),
        provided_api_key(request).as_deref(),
    ) {
        return Response::json(
            200,
            &json!({
                "ok": true,
                "detail": "withheld",
                "note": "服务绑在对外地址上，且请求没带有效的 YANSHI_API_KEY ⇒ 只报存活状态与 wasm；用 X-Yanshi-Key 头带密钥可取完整信息（别放 URL ⇒ 会进访问日志）",
                "wasm": wasm_available(state),
            }),
        );
    }
    let documents = state
        .workspace
        .read()
        .map(|workspace| workspace.len())
        .unwrap_or(0);
    let (gpu_available, gpu_reason) = gpu_probe();
    let mut body = json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "commit": option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
        "built": option_env!("YANSHI_BUILD_TIME").unwrap_or("unknown"),
        "build": build_identity(),
        "documents": documents,
        "requests": state.requests.load(Ordering::Relaxed),
        "connections": state.connections.load(Ordering::Relaxed),
        "uptime_ms": yanshi_core::now_ms() - state.started_at,
        "profiles": state.registry.profiles().iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        "tools": state.registry.len(),
        "wasm": wasm_available(state),
        "cache": cache_stats(state),
        "alloc_probe_sites": yanshi_render::alloc_probe::sites_snapshot()
            .iter()
            .map(|(file, bytes, count)| {
                (
                    String::from(*file),
                    serde_json::json!({"bytes": bytes, "count": count}),
                )
            })
            .collect::<serde_json::Map<_, _>>(),
        "alloc_probe": yanshi_render::alloc_probe::snapshot()
            .iter()
            .map(|(name, bytes, count)| {
                (
                    String::from(*name),
                    serde_json::json!({"bytes": bytes, "count": count}),
                )
            })
            .collect::<serde_json::Map<_, _>>(),
        "bitmap_cache": bitmap_cache_stats(state),
        "region_cache": region_cache_stats(state),
        "below_reuse": below_reuse_count(state),
        "below_missing": below_missing_count(state),
        "below_wanted": below_wanted_count(state),
        "below_groups": below_groups_count(state),
        "below_groups_peak": below_groups_peak_count(state),
        "render_backend": yanshi_render::last_backend().as_str(),
        "gpu_probe": {
            "available": gpu_available,
            "reason": gpu_reason,
        },
        "gpu_adapter_note": gpu_reason,
        "max_channel_delta": render_delta_json(),
        "gpu_stage_upload_us": stage_timing_json()["upload_us"].clone(),
        "gpu_stage_submit_us": stage_timing_json()["submit_us"].clone(),
        "gpu_stage_readback_us": stage_timing_json()["readback_us"].clone(),
        "gpu_stage_verify_us": stage_timing_json()["verify_us"].clone(),
        "gpu_stage_gpu_us": stage_timing_json()["gpu_us"].clone(),
        "gpu_stage_copy_us": stage_timing_json()["copy_us"].clone(),
        "gpu_stage_calls": stage_timing_json()["calls"].clone(),
    "verified_blobs": stage_timing_len(),
        "selfcheck_max_channel_delta": gpu_selfcheck_delta(),
        "max_channel_delta_note": gpu_selfcheck_note(),
        "gpu_mode": GPU_MODE.get().cloned().unwrap_or_else(|| "auto".to_owned()),
        "blob_fsync": if state
            .workspace
            .read()
            .map(|workspace| workspace.store().unsupported_sync())
            .unwrap_or(false)
        {
            "unsupported"
        } else {
            "ok"
        },
        "rss_bytes": rss_bytes(),
    });
    if let Some(map) = body.as_object_mut() {
        map.insert(
            "max_body_bytes".to_owned(),
            json!(crate::http::MAX_BODY_BYTES),
        );
        map.insert(
            "max_upload_bytes".to_owned(),
            json!(yanshi_server::file_source::max_upload_bytes()),
        );
        map.insert(
            "journal_fsync".to_owned(),
            json!(yanshi_server::persist::fsync_enabled()),
        );
    }
    Response::json(200, &body)
}

fn below_groups_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!(0);
    };
    json!(workspace.below_groups_count())
}

fn below_groups_peak_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!(0);
    };
    json!(workspace.below_groups_peak())
}

fn below_reuse_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_reuse_count())
}

fn region_cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (hits, misses, stale, evicted) = workspace.region_cache_hits_misses();
    json!({"hits": hits, "misses": misses, "stale": stale, "evicted": evicted})
}

fn below_missing_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_missing_count())
}

fn below_wanted_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_wanted_count())
}

#[cfg(feature = "gpu")]
fn gpu_adapter_probe() -> (bool, String) {
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        use std::task::{Context, Poll};
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut fut = Box::pin(fut);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(a) => {
            let info = a.get_info();
            let device_ok = block_on(a.request_device(&wgpu::DeviceDescriptor::default()))
                .map(|(_, _)| true)
                .unwrap_or(false);
            let detail = format!(
                "adapter:{:?}:{:?}:{}:device={}",
                info.backend, info.device_type, info.name, device_ok
            );
            (true, detail)
        }
        Err(e) => (false, format!("no_adapter:{e:?}")),
    }
}

#[cfg(not(feature = "gpu"))]
fn gpu_adapter_probe() -> (bool, String) {
    (false, "feature_gpu_not_enabled".to_owned())
}

fn stage_timing_len() -> usize {
    yanshi_render::verified_blobs_len()
}

fn render_delta_json() -> serde_json::Value {
    match yanshi_render::render_delta() {
        Some(v) => serde_json::json!(v),
        None => serde_json::Value::Null,
    }
}

fn stage_timing_json() -> serde_json::Value {
    let (upload, submit, readback, verify, gpu, calls) = yanshi_render::gpu_stage_timing();
    serde_json::json!({
        "upload_us": upload,
        "submit_us": submit,
        "readback_us": readback,
        "verify_us": verify,
        "gpu_us": gpu,
        "copy_us": yanshi_render::gpu_copy_timing(),
        "calls": calls,
    })
}

#[cfg(feature = "gpu")]
fn gpu_selfcheck_delta() -> serde_json::Value {
    match crate::gpu_policy::selfcheck::run() {
        Some(r) => serde_json::json!(r.max_channel_delta),
        None => serde_json::Value::Null,
    }
}

#[cfg(not(feature = "gpu"))]
fn gpu_selfcheck_delta() -> serde_json::Value {
    serde_json::Value::Null
}

#[cfg(feature = "gpu")]
fn gpu_selfcheck_note() -> String {
    match crate::gpu_policy::selfcheck::run() {
        Some(r) => format!(
            "本条是**自检**的差值（{} 像素与 CPU 真值逐位对比）；\
             **渲染路**的差值在 `max_channel_delta`；**渲染路未做比对时为 null**（§6.3）",
            r.pixels
        ),
        None => "本机没有可用 GPU 适配器 ⇒ 未做 GPU／CPU 比对（§6.3）".to_owned(),
    }
}

#[cfg(not(feature = "gpu"))]
fn gpu_selfcheck_note() -> String {
    "构建未开启 gpu feature ⇒ 未做 GPU／CPU 比对（§6.3）".to_owned()
}

fn gpu_probe() -> (bool, String) {
    let mode = GPU_MODE.get().map(String::as_str).unwrap_or("auto");
    if mode == "off" {
        return (false, "disabled_by_flag".to_owned());
    }
    static CACHED_GPU_PROBE: std::sync::OnceLock<(bool, String)> = std::sync::OnceLock::new();
    CACHED_GPU_PROBE.get_or_init(gpu_probe_uncached).clone()
}

fn gpu_probe_uncached() -> (bool, String) {
    let mut has_render_node = false;
    if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("renderD") {
                has_render_node = true;
                break;
            }
        }
    }
    let mut has_bound_driver = false;
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("card")
                && !name.contains('-')
                && std::fs::metadata(entry.path().join("device/driver")).is_ok()
            {
                has_bound_driver = true;
                break;
            }
        }
    }
    let (adapter_ok, adapter_reason) = gpu_adapter_probe();
    if adapter_reason != "feature_gpu_not_enabled" {
        return (adapter_ok, adapter_reason);
    }
    if has_render_node {
        let reason = if has_bound_driver {
            "render_node_present".to_owned()
        } else {
            "render_node_without_bound_driver".to_owned()
        };
        (true, reason)
    } else {
        (false, "host_has_no_render_node".to_owned())
    }
}

fn bitmap_cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (hits, misses) = workspace.bitmap_cache_hits_misses();
    let missed_bytes = workspace.bitmap_cache_missed_bytes();
    json!({"hits": hits, "misses": misses, "missed_bytes": missed_bytes})
}

fn cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (tiles, used_bytes, evictions, misses, hits) = workspace.cache_stats();
    json!({
        "tiles": tiles,
        "used_bytes": used_bytes,
        "evictions": evictions,
        "misses": misses,
        "hits": hits,
        "pixel_bytes_estimate": workspace.pixel_bytes_estimate(),
    })
}

fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages.saturating_mul(4096))
}

fn list_documents(state: &ServerState, request: &Request) -> Response {
    if let Some(response) = require_local_or_key(state, request) {
        return response;
    }
    let Ok(workspace) = state.workspace.read() else {
        return internal("工作区锁中毒");
    };
    match workspace.list_documents() {
        Ok(documents) => Response::json(200, &json!({"ok": true, "documents": documents})),
        Err(error) => Response::from_error(&error),
    }
}

fn create_document(state: &ServerState, request: &Request) -> Response {
    let body = match request.json() {
        Ok(body) => body,
        Err(error) => return crate::http::bad_request(format!("请求体不是合法 JSON：{error}")),
    };
    let doc_id = body
        .get("doc_id")
        .and_then(Value::as_str)
        .unwrap_or(&state.options.doc_id)
        .to_owned();
    if let Some(from) = body.get("copy_from").and_then(Value::as_str) {
        let from = from.to_owned();
        let from_token = body
            .get("from_token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .unwrap_or("human:web")
            .to_owned();
        if let Some(response) = require_write_access(state, request) {
            return response;
        }
        let source = match authorize_with_token(state, &from, from_token) {
            Ok(principal) => principal,
            Err(response) => return response,
        };
        if !source.role.can_edit() {
            return Response::from_error(&YanshiError::new(
                ErrorCode::PermissionDenied,
                ErrorContext::detail(format!(
                    "源文档令牌的角色是 {} ⇒ 只读链接不能另存为可写副本（副本会以 Editor 令牌发还）",
                    source.role.as_str()
                )),
            ));
        }
        let Ok(mut workspace) = state.workspace.write() else {
            return internal("工作区锁中毒");
        };
        let copied = match workspace.duplicate_document(&from, &doc_id, &actor, "session:web") {
            Ok(copied) => copied,
            Err(error) => return Response::from_error(&error),
        };
        let (token, evicted) = match workspace.issue_token(&doc_id, &actor, Role::Editor) {
            Ok(pair) => pair,
            Err(error) => return Response::from_error(&error),
        };
        return Response::json(
            200,
            &json!({"ok": true, "doc_id": doc_id, "token": token.as_str(),
                    "tokens_evicted": evicted,
                    "copied_atoms": copied, "copy_from": from}),
        );
    }
    let dimension = |key: &str, default: u32| -> Result<u32, String> {
        match body.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(value) => match value.as_u64() {
                Some(number) => u32::try_from(number)
                    .map_err(|_| format!("{key} 太大（{number}）⇒ 最大 {}", u32::MAX)),
                None => Err(format!(
                    "{key} 必须是正整数（画布边长），得到 {value} ⇒ 非法值不会静默回退成默认值"
                )),
            },
        }
    };
    let width = match dimension("width", state.options.width) {
        Ok(value) => value,
        Err(detail) => return crate::http::bad_request(detail),
    };
    let height = match dimension("height", state.options.height) {
        Ok(value) => value,
        Err(detail) => return crate::http::bad_request(detail),
    };
    let actor = body
        .get("actor")
        .and_then(Value::as_str)
        .unwrap_or("human:web")
        .to_owned();
    let requested_role = match request.param("role").unwrap_or("editor") {
        "viewer" => Role::Viewer,
        "editor" => Role::Editor,
        "owner" => Role::Owner,
        other => {
            return Response::from_error(&YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!("未知角色 {other}（可用：viewer / editor / owner）")),
            ))
        }
    };
    if let Some(response) = require_write_access(state, request) {
        return response;
    }
    if matches!(requested_role, Role::Owner) {
        if let Some(key) = expected_api_key() {
            let provided = provided_api_key(request);
            if !provided
                .as_deref()
                .is_some_and(|value| secrets_equal(value, &key))
            {
                return Response::from_error(&YanshiError::new(
                    ErrorCode::PermissionDenied,
                    ErrorContext::detail(
                        "已配置 YANSHI_API_KEY ⇒ 签发 owner 角色令牌必须在 X-Yanshi-Key 头带上密钥"
                            .to_owned(),
                    ),
                ));
            }
        }
    }
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    let mut spec = NewDocument::new(doc_id.clone(), width, height);
    if let Some(background) = body.get("background") {
        if !background.is_null() {
            if !background.is_object() {
                return crate::http::bad_request(
                    "background 必须是对象 {r,g,b,a}（0..255；缺省不透明白）".to_owned(),
                );
            }
            spec.background = background.clone();
        }
    }
    if let Err(error) = workspace.open_or_create(spec, &actor, "session:web") {
        return Response::from_error(&error);
    }
    let (token, evicted) = match workspace.issue_token(&doc_id, &actor, requested_role) {
        Ok(pair) => pair,
        Err(error) => return Response::from_error(&error),
    };
    let summary = workspace
        .summary_json(&doc_id)
        .unwrap_or_else(|_| json!({ "doc_id": doc_id }));
    Response::json(
        200,
        &json!({
            "ok": true,
            "doc_id": doc_id,
            "token": token.as_str(),
            "tokens_evicted": evicted,
            "width": width,
            "height": height,
            "url": format!("/?doc={doc_id}&token={token}"),
            "document": summary,
        }),
    )
}

fn origin_is_local(origin: &str) -> bool {
    let after_scheme = origin.split("://").nth(1).unwrap_or(origin);
    let authority = after_scheme.split('/').next().unwrap_or("");
    let host = authority
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(authority);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    is_loopback_host(host)
}

fn secrets_equal(provided: &str, expected: &str) -> bool {
    provided.len() == expected.len()
        && provided
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |acc, (a, b)| acc | u8::from(a != b))
            == 0
}

fn expected_api_key() -> Option<String> {
    std::env::var("YANSHI_API_KEY")
        .ok()
        .filter(|value| !value.is_empty())
}

fn provided_api_key(request: &Request) -> Option<String> {
    if request.param("key").is_some() {
        yanshi_server::diagnostics::log_line(
            "API 密钥经 ?key= 查询串传入 ⇒ 它会进访问日志；推荐改用 X-Yanshi-Key 头",
        );
    }
    request
        .header("x-yanshi-key")
        .map(str::to_owned)
        .or_else(|| request.param("key").map(str::to_owned))
}

fn health_detail_allowed(
    bind: &str,
    expected_key: Option<&str>,
    provided_key: Option<&str>,
) -> bool {
    if bind_is_loopback(bind) {
        return true;
    }
    match (expected_key, provided_key) {
        (Some(expected), Some(provided)) => secrets_equal(provided, expected),
        _ => false,
    }
}

fn require_write_access(state: &ServerState, request: &Request) -> Option<Response> {
    if state.options.read_only {
        return Some(crate::http::forbidden(
            "服务处于只读模式（--read-only）⇒ 拒绝写入操作；如需编辑请去掉 --read-only 启动",
        ));
    }
    require_local_or_key(state, request)
}

fn require_local_or_key(state: &ServerState, request: &Request) -> Option<Response> {
    let foreign_browser = request
        .header("origin")
        .is_some_and(|origin| !origin_is_local(origin));
    if bind_is_loopback(&state.options.bind) && !foreign_browser {
        return None;
    }
    let expected = expected_api_key();
    let provided = provided_api_key(request);
    match expected {
        None => Some(Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(if foreign_browser {
                "本服务绑在回环上，但这个请求带着外来的 Origin（DNS rebinding 与浏览器反代都是这个形状）\
                     ⇒ 匿名签发写权限令牌只留给**本机 Origin** 的请求。两条出路：\
                     ① 本机用 ⇒ 直接开 http://127.0.0.1 或 http://localhost；\
                     ② 确实经域名对外服务 ⇒ 设 YANSHI_API_KEY=<密钥>，请求时用 X-Yanshi-Key 头带上（别放 ?key= ⇒ URL 会进访问日志与浏览器历史）"
                        .to_owned()
            } else {
                "服务端绑在对外地址上，但没配 YANSHI_API_KEY ⇒ 拒绝匿名签发写权限令牌。                                 两条出路：① 只在本机用 ⇒ 用 --bind 127.0.0.1:8080 启动；                                 ② 确实要对外 ⇒ 设 YANSHI_API_KEY=<密钥>，请求时用 X-Yanshi-Key 头带上（别放 ?key= ⇒ URL 会进访问日志与浏览器历史）"
                        .to_owned()
            }),
        ))),
        Some(key) => {
            if provided
                .as_deref()
                .is_some_and(|value| secrets_equal(value, &key))
            {
                None
            } else {
                Some(Response::from_error(&YanshiError::new(
                    ErrorCode::PermissionDenied,
                    ErrorContext::detail(
                        "密钥不对（或没带）⇒ 对外绑定时签发写权限令牌需要 X-Yanshi-Key 头带上 YANSHI_API_KEY（?key= 兼容但不推荐：会进访问日志）"
                            .to_owned(),
                    ),
                )))
            }
        }
    }
}

fn import_dir(root: &std::path::Path) -> PathBuf {
    root.join(".imports")
}

fn is_safe_upload_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

const DEFAULT_MAX_IMPORT_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const _: () = assert!(DEFAULT_MAX_IMPORT_TOTAL_BYTES > 349 * 1024 * 1024);

fn max_import_total_bytes() -> u64 {
    std::env::var("YANSHI_MAX_IMPORT_TOTAL_BYTES")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MAX_IMPORT_TOTAL_BYTES)
}

fn import_document(state: &ServerState, request: &Request) -> Response {
    if let Some(response) = require_write_access(state, request) {
        return response;
    }
    let Some(root) = state.options.root.clone() else {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(
                "导入工程包需要落盘工作区（启动时给 --root）⇒ 纯内存模式没有地方放它".to_owned(),
            ),
        ));
    };
    if request.param("begin").is_some() {
        return import_begin(&root);
    }
    let Some(upload_id) = request.param("upload").map(str::to_owned) else {
        return crate::http::bad_request(
            "导入工程包要分三步：① ?begin=1 建会话；② ?upload=<id>&offset=<已上传字节数> 传分片；\
             ③ ?upload=<id>&finish=1 落盘并签发令牌",
        );
    };
    if !is_safe_upload_id(&upload_id) {
        return crate::http::bad_request("upload id 形状不合法（只允许字母数字与 -_）");
    }
    if request.param("finish").is_some() {
        return import_finish(state, request, &upload_id);
    }
    import_chunk(request, &root, &upload_id)
}

fn import_begin(root: &std::path::Path) -> Response {
    let dir = import_dir(root);
    if let Err(error) = std::fs::create_dir_all(&dir) {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("建不了导入临时目录 {}：{error}", dir.display())),
        ));
    }
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 3600);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let stale = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .map(|modified| modified < cutoff)
                .unwrap_or(false);
            if stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let upload_id = yanshi_core::Ulid::new().encode();
    let path = dir.join(format!("{upload_id}.part"));
    if let Err(error) = std::fs::write(&path, []) {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("建不了上传文件 {}：{error}", asset_label(&path))),
        ));
    }
    Response::json(
        200,
        &json!({
            "ok": true,
            "upload_id": upload_id,
            "received": 0,
            "max_chunk_bytes": crate::http::MAX_BODY_BYTES,
            "max_total_bytes": max_import_total_bytes(),
        }),
    )
}

fn import_chunk(request: &Request, root: &std::path::Path, upload_id: &str) -> Response {
    let path = import_dir(root).join(format!("{upload_id}.part"));
    let Ok(metadata) = std::fs::metadata(&path) else {
        return Response::from_error(&YanshiError::new(
            ErrorCode::ReferenceNotFound,
            ErrorContext::detail(format!(
                "上传会话 {upload_id} 不存在（可能已过期被清理）⇒ 请从 ?begin=1 重新开始"
            )),
        ));
    };
    let received = metadata.len();
    let Some(offset) = request
        .param("offset")
        .and_then(|text| text.parse::<u64>().ok())
    else {
        return crate::http::bad_request(
            "分片要带 ?offset=<服务端已收到的字节数>（begin/finish 两回复里都有）",
        );
    };
    if offset != received {
        return Response::from_error(&YanshiError::new(
            ErrorCode::Conflict,
            ErrorContext::detail(format!(
                "分片偏移不符：服务端已经有 {received} 字节，而这一片从 {offset} 开始 ⇒ 请从 {received} 续传（少一段会让导入出来的文档悄悄缺内容）"
            )),
        ));
    }
    let projected = received.saturating_add(request.body.len() as u64);
    let cap = max_import_total_bytes();
    if projected > cap {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!(
                "这一片会让累计上传达到 {projected} 字节，超过单会话上限 {cap} ⇒ 请改用更大的工程包存储位置，或提高环境变量 YANSHI_MAX_IMPORT_TOTAL_BYTES（当前已收到 {received} 字节）"
            )),
        ));
    }
    let appended = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().append(true).open(&path)?;
        file.write_all(&request.body)?;
        file.flush()
    })();
    if let Err(error) = appended {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("写不进上传文件 {}：{error}", asset_label(&path))),
        ));
    }
    Response::json(
        200,
        &json!({
            "ok": true,
            "upload_id": upload_id,
            "received": received + request.body.len() as u64,
        }),
    )
}

fn import_finish(state: &ServerState, request: &Request, upload_id: &str) -> Response {
    let Some(root) = state.options.root.as_ref() else {
        return internal("导入收尾时工作区根目录消失了");
    };
    let path = import_dir(root).join(format!("{upload_id}.part"));
    let Ok(bytes) = std::fs::read(&path) else {
        return Response::from_error(&YanshiError::new(
            ErrorCode::ReferenceNotFound,
            ErrorContext::detail(format!(
                "上传会话 {upload_id} 不存在（可能已过期被清理）⇒ 请重新上传"
            )),
        ));
    };
    let _ = std::fs::remove_file(&path);
    if bytes.is_empty() {
        return crate::http::bad_request("上传内容为空 ⇒ 这不是一个 .yanshi 工程包");
    }
    let doc_id = match request.param("doc_id") {
        None => None,
        Some(raw) => {
            if let Err(error) = yanshi_server::persist::FileStore::validate_doc_id(raw) {
                return Response::from_error(&error);
            }
            Some(raw.to_owned())
        }
    };
    let actor = "human:web";
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    let imported = match workspace.import_project(&bytes, doc_id.as_deref()) {
        Ok(value) => value,
        Err(error) => return Response::from_error(&error),
    };
    let Some(doc_id) = imported.get("doc_id").and_then(Value::as_str) else {
        return internal("导入成功却没有回 doc_id");
    };
    let (token, evicted) = match workspace.issue_token(doc_id, actor, Role::Editor) {
        Ok(pair) => pair,
        Err(error) => return Response::from_error(&error),
    };
    Response::json(
        200,
        &json!({
            "ok": true,
            "doc_id": doc_id,
            "token": token.as_str(),
            "tokens_evicted": evicted,
            "url": format!("/?doc={doc_id}&token={token}"),
            "atoms": imported.get("atoms").cloned().unwrap_or(Value::Null),
            "blobs": imported.get("blobs").cloned().unwrap_or(Value::Null),
            "entries": imported.get("entries").cloned().unwrap_or(Value::Null),
            "had_render": imported.get("had_render").cloned().unwrap_or(Value::Null),
        }),
    )
}

fn authorize(
    state: &ServerState,
    request: &Request,
    doc_id: &str,
) -> Result<yanshi_server::Principal, Response> {
    let token = request
        .token()
        .map(|text| yanshi_server::CapabilityToken::parse(&text))
        .transpose()
        .map_err(|error| Response::from_error(&error))?;
    let mut workspace = state
        .workspace
        .write()
        .map_err(|_| internal("工作区锁中毒"))?;
    workspace
        .authorize(doc_id, token.as_ref(), TransportKind::Http, "local:http")
        .map_err(|error| Response::from_error(&error))
}

fn authorize_with_token(
    state: &ServerState,
    doc_id: &str,
    token: &str,
) -> Result<yanshi_server::Principal, Response> {
    let token = if token.is_empty() {
        None
    } else {
        Some(
            yanshi_server::CapabilityToken::parse(token)
                .map_err(|error| Response::from_error(&error))?,
        )
    };
    let mut workspace = state
        .workspace
        .write()
        .map_err(|_| internal("工作区锁中毒"))?;
    workspace
        .authorize(doc_id, token.as_ref(), TransportKind::Http, "local:http")
        .map_err(|error| Response::from_error(&error))
}

fn document_summary(state: &ServerState, request: &Request, doc_id: &str) -> Response {
    if let Err(response) = authorize(state, request, doc_id) {
        return response;
    }
    let Ok(workspace) = state.workspace.read() else {
        return internal("工作区锁中毒");
    };
    let size = workspace
        .document(doc_id)
        .map(|document| (document.state().width, document.state().height));
    match workspace.summary_json(doc_id) {
        Ok(summary) => {
            let mut body = json!({"ok": true, "document": summary});
            if let Some((width, height)) = size {
                body["width"] = json!(width);
                body["height"] = json!(height);
            }
            Response::json(200, &body)
        }
        Err(error) => Response::from_error(&error),
    }
}

fn diagnostics_route(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    if workspace.document(&doc_id).is_none() {
        let spec = NewDocument::new(doc_id.clone(), state.options.width, state.options.height);
        if let Err(error) = workspace.open_or_create(spec, "local:http", "session:http") {
            return Response::from_error(&error);
        }
    }
    let facts = web_diagnostics_facts(state, request, &principal, workspace.len());
    let bundle = match yanshi_server::diagnostics::collect(
        &workspace,
        &yanshi_server::DiagnosticsRequest {
            doc_id: doc_id.clone(),
            facts,
            limits: yanshi_server::Limits::default(),
        },
    ) {
        Ok(bundle) => bundle,
        Err(error) => return Response::from_error(&error),
    };
    let zip = match bundle.zip() {
        Ok(zip) => zip,
        Err(error) => return Response::from_error(&error),
    };
    Response::bytes(200, "application/zip", zip)
        .with_header(
            "Content-Disposition",
            format!("attachment; filename=\"yanshi-diagnostics-{doc_id}.zip\""),
        )
        .with_header("Cache-Control", "no-store")
        .with_header(
            "X-Yanshi-Diagnostics-Entries",
            bundle.entry_names().join(","),
        )
}

fn diagnostics_secrets(request: &Request) -> Vec<String> {
    let mut secrets = Vec::new();
    for value in [request.token(), request.param("key").map(str::to_owned)]
        .into_iter()
        .flatten()
    {
        if value.len() >= 4 {
            secrets.push(value);
        }
    }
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

fn web_diagnostics_facts(
    state: &ServerState,
    request: &Request,
    principal: &yanshi_server::Principal,
    open_documents: usize,
) -> yanshi_server::SurfaceFacts {
    yanshi_server::SurfaceFacts {
        surface: "web".to_owned(),
        build: json!({
            "name": "yanshi-serve",
            "version": env!("CARGO_PKG_VERSION"),
            "commit": option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
            "built": option_env!("YANSHI_BUILD_TIME").unwrap_or("unknown"),
            "transport": "http",
        }),
        config: json!({
            "bind": state.options.bind,
            "root": state.options.root.as_ref().map(|root| root.display().to_string()),
            "doc_id": state.options.doc_id,
            "width": state.options.width,
            "height": state.options.height,
            "profiles": state.options.profiles.iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
            "max_connections": state.options.max_connections,
            "push_interval_ms": state.options.push_interval_ms,
            "rewrite_blob_urls": state.options.rewrite_blob_urls,
            "wasm_dir": state.options.wasm_dir.as_ref().map(|dir| dir.display().to_string()),
            "brand_dir": state.options.brand_dir.as_ref().map(|dir| dir.display().to_string()),
            "medium_dir": state.options.medium_dir.as_ref().map(|dir| dir.display().to_string()),
            "assets_dir": state.options.assets_dir.as_ref().map(|dir| dir.display().to_string()),
            "log_ring_capacity": yanshi_server::diagnostics::LOG_RING_CAPACITY,
        }),
        extra: json!({
            "requests": state.requests.load(Ordering::Relaxed),
            "connections": state.connections.load(Ordering::Relaxed),
            "role": principal.role.as_str(),
            "actor": principal.actor.clone(),
            "open_documents": open_documents,
            "uptime_ms": yanshi_core::now_ms().saturating_sub(state.started_at),
        }),
        secrets: diagnostics_secrets(request),
    }
}

fn close_document(state: &ServerState, request: &Request, doc_id: &str) -> Response {
    let principal = match authorize(state, request, doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if !principal.role.can_edit() {
        return crate::http::forbidden(format!(
            "该 token 的角色是 {} ⇒ 不允许关闭文档（关闭会影响正在编辑的会话）",
            principal.role.as_str()
        ));
    }
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    let closed = workspace.close_document(doc_id);
    let persisted = workspace
        .list_documents()
        .map(|documents| documents.iter().any(|summary| summary.doc_id == doc_id))
        .unwrap_or(false);
    Response::json(
        200,
        &json!({
            "ok": true,
            "closed": closed,
            "persisted": persisted,
            "deleted": false,
            "note": if persisted { "已关闭内存中的文档；磁盘上的工作区仍然保留（要真删请用 DELETE /api/documents/<id>?confirm=<id>）" } else { "已关闭" },
        }),
    )
}

fn delete_document(state: &ServerState, request: &Request, doc_id: &str) -> Response {
    if let Some(response) = require_write_access(state, request) {
        return response;
    }
    let principal = match authorize(state, request, doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if !principal.role.can_revert_others() {
        return crate::http::forbidden(format!(
            "该 token 的角色是 {} ⇒ 仅 Owner 允许永久删除文档",
            principal.role.as_str()
        ));
    }
    match request.param("confirm") {
        Some(confirm) if confirm == doc_id => {}
        Some(confirm) => {
            let detail = format!(
                "confirm={confirm} 与要删的文档 {doc_id} 不一致 ⇒ 删除不可逆，请把文档 id 原样再写一遍"
            );
            return crate::http::bad_request(detail);
        }
        None => {
            let detail =
                format!("删除不可逆 ⇒ 必须带 ?confirm={doc_id}（把要删的文档 id 原样写一遍）");
            return crate::http::bad_request(detail);
        }
    }
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    match workspace.delete_document(doc_id) {
        Ok(value) => Response::json(200, &value),
        Err(error) => Response::from_error(&error),
    }
}

#[cfg(feature = "raw")]
fn raw_upload_probe(body: &[u8]) -> Option<Value> {
    let probe = yanshi_render::probe_raw_source(body)?;
    Some(json!({
        "format": "raw",
        "source_format": probe.source_format,
        "make": probe.make,
        "model": probe.model,
    }))
}

#[cfg(not(feature = "raw"))]
fn raw_upload_probe(_body: &[u8]) -> Option<Value> {
    None
}

fn blob_upload(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if !principal.role.can_edit() {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PermissionDenied,
            ErrorContext::detail("该 token 不允许上传 blob"),
        ));
    }
    let limit = yanshi_server::file_source::max_upload_bytes();
    if request.body.is_empty() {
        return crate::http::bad_request("上传内容为空");
    }
    if request.body.len() > limit {
        return Response::json(
            413,
            &json!({"ok": false, "error_code": "resource_exhausted", "retryable": false,
                    "context": {"detail": format!("上传 {} 字节超过上限 {limit}", request.body.len())}}),
        );
    }
    let declared_mime = request
        .header("content-type")
        .unwrap_or("application/octet-stream")
        .to_owned();
    let mut mime_type = declared_mime.clone();
    let mut body = request.body.clone();
    let mut decoded_from = Value::Null;
    let encoded_original = request.header("x-yanshi-preserve-encoded") == Some("1");
    if encoded_original {
        mime_type = if request.body.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png".to_owned()
        } else if yanshi_render::jpeg::is_jpeg(&request.body) {
            "image/jpeg".to_owned()
        } else {
            return crate::http::bad_request("保留压缩参考图只支持 PNG/JPEG 字节");
        };
    } else if let Some(summary) = raw_upload_probe(&request.body) {
        decoded_from = summary;
        mime_type = yanshi_render::RAW_SOURCE_MIME.to_owned();
    } else if declared_mime.eq_ignore_ascii_case("image/png") {
        match yanshi_render::png::decode_png(&request.body) {
            Some((width, height, rgba)) => {
                decoded_from = json!({"format": "png", "width": width, "height": height});
                body = rgba;
                mime_type = "image/x-yanshi-raw".to_owned();
            }
            None => {
                return crate::http::bad_request(
                    "PNG 解码失败（本仓库只支持 8 位、非隔行的 RGB/RGBA PNG）",
                );
            }
        }
    } else if declared_mime.eq_ignore_ascii_case("image/jpeg")
        || yanshi_render::jpeg::is_jpeg(&request.body)
    {
        match yanshi_render::jpeg::decode_jpeg(&request.body) {
            Some((width, height, rgba)) => {
                decoded_from = json!({"format": "jpeg", "width": width, "height": height});
                body = rgba;
                mime_type = "image/x-yanshi-raw".to_owned();
            }
            None => {
                return crate::http::bad_request(
                    "JPEG 解码失败（只支持 baseline/渐进式灰度与 RGB 彩色 JPEG；CMYK 请先转成 PNG）",
                );
            }
        }
    } else if declared_mime.eq_ignore_ascii_case("image/webp") {
        return crate::http::bad_request(
            "本仓库自带的解码器只支持 PNG/JPEG；WebP 请在界面里导入（浏览器会先解码），\
             或先转成 PNG（见设计 791 行）",
        );
    }
    let store = {
        let Ok(workspace) = state.workspace.read() else {
            return internal("工作区锁中毒");
        };
        workspace.store()
    };
    // PF-01: perform CAS disk write outside workspace lock
    match store.put(&body) {
        Ok(hash) => {
            if encoded_original {
                let Ok(workspace) = state.workspace.read() else {
                    return internal("工作区锁中毒");
                };
                if let Err(reason) =
                    record_reference_source(state, &workspace, &doc_id, &hash.to_string())
                {
                    return internal(&format!("保存参考图来源归属失败: {reason}"));
                }
            }
            state.record_derived_hash(&hash.to_string(), &doc_id);
            Response::json(
                200,
                &json!({"ok": true, "blob_hash": hash.to_string(), "size": body.len(),
                        "mime_type": mime_type, "decoded_from": decoded_from,
                        "encoded_original": encoded_original}),
            )
        }
        Err(error) => Response::from_error(&error),
    }
}

fn reference_document_generation(workspace: &Workspace, doc_id: &str) -> Option<String> {
    workspace
        .document(doc_id)?
        .log()
        .atoms()
        .first()
        .map(|atom| atom.id.to_string())
}

fn record_reference_source(
    state: &ServerState,
    workspace: &Workspace,
    doc_id: &str,
    hash: &str,
) -> std::result::Result<(), String> {
    let Some(root) = &state.options.root else {
        return Ok(());
    };
    let generation = reference_document_generation(workspace, doc_id)
        .ok_or_else(|| "参考图文档尚未初始化".to_owned())?;
    let path = root.join(".reference-sources.json");
    let mut registry: std::collections::BTreeMap<String, Value> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::collections::BTreeMap::new()
        }
        Err(error) => return Err(error.to_string()),
    };
    let mut sources = std::collections::BTreeSet::<String>::new();
    if let Some(entry) = registry.get(doc_id) {
        if entry.get("generation").and_then(Value::as_str) == Some(generation.as_str()) {
            if let Some(previous) = entry.get("blob_hash").and_then(Value::as_str) {
                sources.insert(previous.to_owned());
            }
            if let Some(previous) = entry.get("blob_hashes").and_then(Value::as_array) {
                sources.extend(previous.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
    }
    sources.insert(hash.to_owned());
    registry.insert(
        doc_id.to_owned(),
        json!({"generation": generation, "blob_hashes": sources}),
    );
    let bytes = serde_json::to_vec(&registry).map_err(|error| error.to_string())?;
    let temporary = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&temporary).map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
    }
    std::fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
    Ok(())
}

fn reference_source_owned(
    state: &ServerState,
    workspace: &Workspace,
    doc_id: &str,
    hash: &str,
) -> bool {
    let Some(root) = &state.options.root else {
        return false;
    };
    let Some(generation) = reference_document_generation(workspace, doc_id) else {
        return false;
    };
    let registry = std::fs::read(root.join(".reference-sources.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    registry
        .as_ref()
        .and_then(|value| value.get(doc_id))
        .map(|entry| {
            entry.get("generation").and_then(Value::as_str) == Some(generation.as_str())
                && (entry.get("blob_hash").and_then(Value::as_str) == Some(hash)
                    || entry
                        .get("blob_hashes")
                        .and_then(Value::as_array)
                        .map(|values| values.iter().any(|value| value.as_str() == Some(hash)))
                        .unwrap_or(false))
        })
        .unwrap_or(false)
}

fn blob_route(state: &ServerState, request: &Request) -> Response {
    match request.param("hash") {
        Some(hash) => blob_by_hash(state, request, hash),
        None => crate::http::bad_request("缺少 blob hash"),
    }
}

fn blob_by_hash(state: &ServerState, request: &Request, hash: &str) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let Ok(hash) = hash.parse::<yanshi_core::BlobHash>() else {
        return crate::http::bad_request("非法 blob hash");
    };
    let store = {
        let Ok(workspace) = state.workspace.read() else {
            return internal("工作区锁中毒");
        };
        let store = workspace.store();
        if !store.exists(&hash) {
            return crate::http::not_found(format!("blob {hash} 不存在"));
        }
        let allowed = principal.role == Role::Owner
            || state.blob_referenced(&workspace, &doc_id, &hash)
            || state.derived_for_doc(&hash.to_string(), &doc_id)
            || reference_source_owned(state, &workspace, &doc_id, &hash.to_string());
        if !allowed {
            return crate::http::forbidden(format!(
                "blob {hash} 不属于文档 {doc_id}（未被其日志引用、也非其派生产物）⇒ \
                 跨文档读 blob 需要 owner 令牌"
            ));
        }
        store
    };
    // PF-01: read blob bytes from CAS outside workspace lock
    match store.get(&hash) {
        Ok(bytes) => Response::bytes(200, sniff_blob_mime(&bytes), bytes)
            .with_header("Cache-Control", "public, max-age=31536000, immutable"),
        Err(error) => Response::from_error(&error),
    }
}

fn sniff_blob_mime(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.len() >= 3 && bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        "image/gif"
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

fn tool_route(state: &ServerState, request: &Request) -> Response {
    let Ok(body) = request.json() else {
        return crate::http::bad_request("请求体不是合法 JSON");
    };
    let Some(name) = body.get("tool").and_then(Value::as_str) else {
        return crate::http::bad_request(
            "缺少 tool 字段。本服务有**两种**调用写法：\
             ① POST /api/tools 的请求体是 {\"tool\": \"<工具名>\", \"arguments\": {…参数…}}；\
             ② POST /api/tools/<工具名> 的请求体**就是参数本身**（平铺）。\
             想知道有哪些工具与参数 ⇒ GET /api/tools（返回与 MCP tools/list 逐字相同的清单）",
        );
    };
    let name = name.to_owned();
    let arguments = body.get("arguments").cloned().unwrap_or_else(|| {
        let mut flat = body.clone();
        if let Value::Object(map) = &mut flat {
            map.remove("tool");
        }
        flat
    });
    tool_call_with(state, request, &name, arguments)
}

fn tool_detail(state: &ServerState, name: &str) -> Response {
    let _ = state; // 详情只读注册表，不需要工作区状态
    match yanshi_server::tools::tool_full_value(name) {
        Some(value) => Response::json(200, &value),
        None => crate::http::not_found(format!(
            "没有工具叫 `{name}` ⇒ 最接近的候选：{} ⇒ 要看全部用 `GET /api/tools` 的精简清单",
            yanshi_server::tools::nearest_tool_names(name).join("／")
        )),
    }
}

fn tool_call(state: &ServerState, request: &Request, name: &str) -> Response {
    let arguments = match request.json() {
        Ok(value) => value,
        Err(error) => return crate::http::bad_request(format!("请求体不是合法 JSON：{error}")),
    };
    tool_call_with(state, request, name, arguments)
}

fn tool_call_with(
    state: &ServerState,
    request: &Request,
    name: &str,
    mut arguments: Value,
) -> Response {
    if !arguments.is_object() {
        return crate::http::bad_request("arguments 必须是 JSON 对象");
    }
    let doc_id = request
        .param("doc")
        .map(str::to_owned)
        .or_else(|| {
            arguments
                .get("doc_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| state.options.doc_id.clone());
    if let Err(error) = yanshi_server::persist::FileStore::validate_doc_id(&doc_id) {
        return crate::http::bad_request(error.to_string());
    }
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if arguments.get("doc_id").is_none() {
        arguments["doc_id"] = json!(doc_id);
    }

    if let Some((status, value)) = control_plane(state, principal.role, &doc_id, name, &arguments) {
        return Response::json(status, &value);
    }

    // PF-01: 外部 URL 拉取在全局 workspace 锁外执行，避免 10-30s 网络 IO 阻塞其他文档与只读请求。
    let prefetched_url = if name == "put_blob"
        && arguments
            .get("data_base64")
            .and_then(Value::as_str)
            .is_none()
    {
        if let Some(url) = arguments
            .get("path")
            .and_then(Value::as_str)
            .filter(|u| yanshi_server::file_source::is_http_url(u))
        {
            match yanshi_server::file_source::fetch_url(url) {
                Ok(fetched) => Some((url.to_owned(), fetched)),
                Err(error) => return Response::from_error(&error),
            }
        } else {
            None
        }
    } else {
        None
    };

    if state.options.read_only && state.registry.get(name).is_some_and(|spec| spec.mutating) {
        return crate::http::forbidden(format!(
            "服务处于只读模式（--read-only）⇒ 拒绝写入类工具 `{name}`"
        ));
    }
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    let pre_create = !state
        .registry
        .get(name)
        .is_some_and(|spec| spec.creates_own_document());
    if pre_create && workspace.document(&doc_id).is_none() {
        let mutating = state.registry.get(name).is_some_and(|spec| spec.mutating);
        let is_default_doc = doc_id == state.options.doc_id;
        if !mutating && !is_default_doc {
            return Response::json(
                404,
                &serde_json::json!({
                    "ok": false,
                    "error_code": "reference_not_found",
                    "retryable": false,
                    "context": {
                        "detail": format!(
                            "文档 {doc_id} 不存在 ⇒ 只读工具不会替调用方新建文档（先用 `POST /api/documents` 建，或用 `list_documents` 核对 id）"
                        )
                    }
                }),
            );
        }
    }
    let existed = pre_create && workspace.document_exists(&doc_id);
    if pre_create && workspace.document(&doc_id).is_none() {
        let spec = NewDocument::new(doc_id.clone(), state.options.width, state.options.height);
        if let Err(error) = workspace.open_or_create(spec, &principal.actor, "session:http") {
            return Response::from_error(&error);
        }
    }
    let owner = principal.role.can_revert_others();
    let diagnostics_facts = web_diagnostics_facts(state, request, &principal, workspace.len());
    let mut context = ToolContext::new(
        &mut workspace,
        doc_id.clone(),
        principal.actor.clone(),
        "session:http",
    )
    .with_owner(owner)
    .with_role(principal.role)
    .with_wait_for_render(true, 500)
    .with_diagnostics_facts(diagnostics_facts);
    if let Some((url, fetched)) = prefetched_url {
        context = context.with_prefetched_url(url, fetched);
    }
    let value = state.registry.call(&mut context, name, &arguments);
    let mut value = if state.options.rewrite_blob_urls {
        let origin = request_origin(state, request);
        rewrite_blob_urls(
            value,
            &doc_id,
            request.token().as_deref(),
            origin.as_deref(),
        )
    } else {
        value
    };
    state.record_derived_blobs(&value, &doc_id);
    if pre_create {
        if let Value::Object(map) = &mut value {
            map.insert("created".to_owned(), json!(!existed));
            map.insert("opened".to_owned(), json!(existed));
        }
    }
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        let status = match value.get("error_code").and_then(Value::as_str) {
            Some("invalid_argument") => 400,
            Some("permission_denied") => 403,
            Some("reference_not_found") | Some("job_not_found") => 404,
            Some("precondition_failed") | Some("conflict") => 409,
            Some("busy") | Some("cancelled") => 409,
            Some("resource_exhausted") | Some("degraded") => 503,
            Some("job_pending") => 202,
            _ => 400,
        };
        return Response::json(status, &value);
    }
    Response::json(200, &value)
}

fn control_plane(
    state: &ServerState,
    role: Role,
    doc_id: &str,
    name: &str,
    arguments: &Value,
) -> Option<(u16, Value)> {
    let wanted = arguments
        .get("doc_id")
        .and_then(Value::as_str)
        .unwrap_or(doc_id);
    match name {
        "get_inflight" => {
            if let Err(error) = yanshi_server::ensure_doc_scope(doc_id, role, wanted) {
                return Some((403, error.to_response()));
            }
            let inflight = if wanted == "*" {
                state.inflight.list()
            } else {
                state.inflight.status(wanted).into_iter().collect()
            };
            Some((
                200,
                json!({
                    "ok": true,
                    "doc_id": wanted,
                    "inflight": inflight,
                    "count": inflight.len(),
                    "begun": state.inflight.begun(),
                    "rejected": state.inflight.rejected(),
                    "cancel_requests": state.inflight.cancel_requests(),
                }),
            ))
        }
        "cancel_operation" => {
            if state.options.read_only {
                return Some((
                    403,
                    YanshiError::new(
                        ErrorCode::PermissionDenied,
                        ErrorContext::detail("服务处于只读模式（--read-only）⇒ 拒绝取消操作"),
                    )
                    .to_response(),
                ));
            }
            if let Err(error) = yanshi_server::ensure_doc_scope(doc_id, role, wanted) {
                return Some((403, error.to_response()));
            }
            if !role.can_edit() {
                return Some((
                    403,
                    YanshiError::new(
                        ErrorCode::PermissionDenied,
                        ErrorContext::detail(format!(
                            "该 token 的角色是 {} ⇒ 不允许取消别人的操作（读类查询不受限）",
                            role.as_str()
                        )),
                    )
                    .to_response(),
                ));
            }
            let info = state.inflight.request_cancel(wanted);
            Some((
                200,
                json!({
                    "ok": true,
                    "doc_id": wanted,
                    "cancelled": info.is_some(),
                    "inflight": info,
                }),
            ))
        }
        _ => {
            if state
                .registry
                .get(name)
                .map(|spec| spec.mutating)
                .unwrap_or(false)
            {
                if let Some(busy) = state.inflight.busy_error(doc_id, yanshi_core::now_ms()) {
                    return Some((409, busy.to_response()));
                }
            }
            None
        }
    }
}

fn request_origin(state: &ServerState, request: &Request) -> Option<String> {
    let bind = state.options.bind.as_str();
    if let Some(host) = request.header("host") {
        let host = host.trim();
        if host_is_trusted(host, bind) {
            return Some(format!("http://{host}"));
        }
    }
    if bind.is_empty() {
        return None;
    }
    bind_host(bind)?;
    Some(format!("http://{bind}"))
}

fn host_is_trusted(host: &str, bind: &str) -> bool {
    let Some((name, _port)) = split_host_port(host) else {
        return false;
    };
    if is_loopback_host(name) {
        return true;
    }
    if bind_host(bind).is_some_and(|bound| bound.eq_ignore_ascii_case(name)) {
        return true;
    }
    public_origin_host().is_some_and(|public| public.eq_ignore_ascii_case(name))
}

fn split_host_port(value: &str) -> Option<(&str, Option<&str>)> {
    if value.is_empty() || value.len() > 255 {
        return None;
    }
    let shaped = value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':' | b'[' | b']')
    });
    if !shaped {
        return None;
    }
    if let Some(rest) = value.strip_prefix('[') {
        let (inner, tail) = rest.split_once(']')?;
        inner.parse::<std::net::Ipv6Addr>().ok()?;
        return match tail {
            "" => Some((inner, None)),
            _ => {
                let port = tail.strip_prefix(':')?;
                port.parse::<u16>().ok().filter(|port| *port != 0)?;
                Some((inner, Some(port)))
            }
        };
    }
    match value.split_once(':') {
        None => Some((value, None)),
        Some((name, port)) => {
            if port.contains(':') {
                return None;
            }
            port.parse::<u16>().ok().filter(|port| *port != 0)?;
            Some((name, Some(port)))
        }
    }
}

fn is_loopback_host(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
        || name
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn bind_host_part(bind: &str) -> &str {
    if let Some(rest) = bind.strip_prefix('[') {
        return rest.split_once(']').map(|(host, _)| host).unwrap_or(bind);
    }
    if bind.matches(':').count() > 1 {
        return bind;
    }
    bind.split_once(':').map(|(host, _)| host).unwrap_or(bind)
}

fn bind_host(bind: &str) -> Option<&str> {
    let name = bind_host_part(bind);
    if name.is_empty() {
        return None;
    }
    let unspecified = name
        .parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.is_unspecified())
        || name
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_unspecified());
    (!unspecified).then_some(name)
}

fn public_origin_host() -> Option<String> {
    let raw = std::env::var("YANSHI_PUBLIC_ORIGIN").ok()?;
    let raw = raw.trim();
    let authority = raw.split_once("://").map_or(raw, |(_scheme, rest)| rest);
    let authority = authority.split('/').next()?;
    let (name, _port) = split_host_port(authority)?;
    Some(name.to_owned())
}

fn rewrite_blob_urls(
    value: Value,
    doc_id: &str,
    token: Option<&str>,
    origin: Option<&str>,
) -> Value {
    /// **★ 生成**绝对**URL（真机报告 P1 #1：`thumb_url` 一直是相对路径 ✗）★**
    fn rewrite_string(text: &str, doc_id: &str, token: Option<&str>) -> Option<String> {
        let hash = text.strip_prefix("yanshi://blob/")?;
        let mut url = format!("/api/blob/{hash}?doc={doc_id}");
        if let Some(token) = token {
            url.push_str(&format!("&token={token}"));
        }
        Some(url)
    }
    fn walk(value: Value, doc_id: &str, token: Option<&str>, origin: Option<&str>) -> Value {
        match value {
            Value::String(text) => match rewrite_string(&text, doc_id, token) {
                Some(url) => Value::String(url),
                None => Value::String(text),
            },
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| walk(item, doc_id, token, origin))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (key, item) in map {
                    let walked = walk(item, doc_id, token, origin);
                    if let (Some(origin), Value::String(text)) = (origin, &walked) {
                        if key.ends_with("_url") && text.starts_with("/api/blob/") {
                            out.insert(
                                format!("{key}_absolute"),
                                Value::String(format!("{origin}{text}")),
                            );
                        }
                    }
                    out.insert(key, walked);
                }
                Value::Object(out)
            }
            other => other,
        }
    }
    walk(value, doc_id, token, origin)
}

fn tools_list_query(request: &Request) -> Result<ToolsListQuery, Response> {
    let mut params = serde_json::Map::new();
    if let Some(q) = request.param("q") {
        params.insert("q".to_owned(), Value::String(q.to_owned()));
    }
    if let Some(profile) = request.param("profile") {
        let names: Vec<Value> = profile
            .split(',')
            .map(|name| Value::String(name.trim().to_owned()))
            .collect();
        params.insert("profile".to_owned(), Value::Array(names));
    }
    for (name, key) in [("limit", "limit"), ("offset", "offset")] {
        if let Some(raw) = request.param(key) {
            match raw.parse::<u64>() {
                Ok(n) => {
                    params.insert(name.to_owned(), json!(n));
                }
                Err(_) => {
                    return Err(crate::http::bad_request(format!(
                        "tools/list 的 {name} 必须是非负整数"
                    )));
                }
            }
        }
    }
    ToolsListQuery::from_json(&Value::Object(params)).map_err(crate::http::bad_request)
}

fn doc_param(request: &Request) -> Result<String, Response> {
    let Some(doc) = request.param("doc") else {
        return Err(crate::http::bad_request("缺少 doc 参数"));
    };
    if doc.trim().is_empty() {
        return Err(crate::http::bad_request("缺少 doc 参数"));
    }
    yanshi_server::persist::FileStore::validate_doc_id(doc)
        .map_err(|error| crate::http::bad_request(error.to_string()))?;
    Ok(doc.to_owned())
}

fn wasm_available(state: &ServerState) -> bool {
    state
        .options
        .wasm_dir
        .as_ref()
        .map(|dir| {
            dir.join("yanshi_wasm.js").is_file() && dir.join("yanshi_wasm_bg.wasm").is_file()
        })
        .unwrap_or(false)
}

fn asset_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "（未知文件）".to_owned())
}

fn wasm_asset(state: &ServerState, file: &str) -> Response {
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

const SAMPLE_FILES: [&str; 6] = [
    "sample-oil.png",
    "sample-watercolor.png",
    "sample-brush.png",
    "sample-reference.png",
    "sample-lake.png",
    "sample-yanshi.png",
];

fn brush_text_asset(state: &ServerState, file: &str) -> Response {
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

fn bind_is_loopback(bind: &str) -> bool {
    is_loopback_host(bind_host_part(bind))
}

fn brush_preview_asset(state: &ServerState, file: &str) -> Response {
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

fn sample_asset(file: &str) -> Response {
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

fn showcase_asset(state: &ServerState, file: &str) -> Response {
    if file.contains("..") || file.contains('/') || file.contains('\\') || !file.ends_with(".png") {
        return crate::http::bad_request("非法展示图名（只接受展示目录下的 *.png）");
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
            return Response::bytes(200, "image/png", bytes)
                .with_header("Cache-Control", "public, max-age=31536000, immutable");
        }
    }
    crate::http::not_found(format!(
        "没有这张展示图：{file} ⇒ 内置的在 assets/showcase/ ✓"
    ))
}

fn palette_asset(state: &ServerState, file: &str) -> Response {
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

fn texture_asset(state: &ServerState, file: &str) -> Response {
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

fn font_asset(state: &ServerState, file: &str) -> Response {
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

fn medium_asset(state: &ServerState, file: &str) -> Response {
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

fn assets_index(state: &ServerState) -> Response {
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

fn index_entries(dir: Option<&std::path::Path>) -> Vec<(String, u64)> {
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

fn index_json(entries: &[(String, u64)]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|(name, bytes)| json!({ "name": name, "bytes": bytes }))
            .collect(),
    )
}

const BRAND_FILES: [(&str, &str); 15] = [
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

const BUILD_ID: &str = match option_env!("YANSHI_COMMIT") {
    Some(commit) => commit,
    None => env!("CARGO_PKG_VERSION"),
};

const SERVICE_WORKER_JS: &str = include_str!("../assets/service-worker.js");

const WEB_MANIFEST_JSON: &str = r##"{ "name": "偃师 Yanshi", "short_name": "偃师", "start_url": "/", "display": "standalone", "background_color": "#ffffff", "theme_color": "#ffffff", "icons": [ { "src": "/brand/svg/icon-light.svg", "sizes": "any", "type": "image/svg+xml" } ] }"##;

fn brand_asset(state: &ServerState, file: &str) -> Response {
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

fn atom_list(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    if let Err(response) = authorize(state, request, &doc_id) {
        return response;
    }
    let parse_query = |key: &str, default: u64| -> Result<u64, String> {
        match request.param(key) {
            None => Ok(default),
            Some(text) => text.parse::<u64>().map_err(|_| {
                format!("{key} 必须是不小于 0 的整数，得到 {text:?} ⇒ 非法值不会静默回退")
            }),
        }
    };
    let since: Seq = match parse_query("since", 0) {
        Ok(value) => value,
        Err(detail) => return crate::http::bad_request(detail),
    };
    let limit: usize = match parse_query("limit", 10_000) {
        Ok(value) => value.min(100_000) as usize,
        Err(detail) => return crate::http::bad_request(detail),
    };
    let Ok(workspace) = state.workspace.read() else {
        return internal("工作区锁中毒");
    };
    let Some(document) = workspace.document(&doc_id) else {
        return crate::http::not_found(format!("文档 {doc_id} 未打开"));
    };
    let atoms: Vec<&yanshi_core::Atom> = document
        .log()
        .iter()
        .filter(|atom| atom.seq > since)
        .take(limit)
        .collect();
    let head = document.head_seq();
    Response::json(
        200,
        &json!({
            "ok": true,
            "doc_id": doc_id,
            "head_seq": head,
            "since": since,
            "count": atoms.len(),
            "atoms": atoms,
        }),
    )
}

fn atom_submit(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if !principal.role.can_edit() {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PermissionDenied,
            ErrorContext::detail(format!(
                "该 token 的角色是 {} ⇒ 不允许提交原子（只读角色可用 GET /api/atoms 读取）",
                principal.role.as_str()
            )),
        ));
    }
    let atom: yanshi_core::Atom = match serde_json::from_slice(&request.body) {
        Ok(atom) => atom,
        Err(error) => {
            return crate::http::bad_request(format!("原子不是合法 JSON（5.1 形状）：{error}"))
        }
    };
    if atom.id.is_empty() {
        return crate::http::bad_request("原子缺少客户端生成的 id（ULID）");
    }
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    if workspace.document(&doc_id).is_none() {
        let spec = NewDocument::new(doc_id.clone(), state.options.width, state.options.height);
        if let Err(error) = workspace.open_or_create(spec, &principal.actor, "session:http") {
            return Response::from_error(&error);
        }
    }
    let owner = principal.role.can_revert_others();
    match workspace.commit(&doc_id, atom, &principal.actor, owner) {
        Ok(result) => {
            let mut value = yanshi_server::tools::commit_response(&result, None, None, Vec::new());
            if let Some(appended) = workspace
                .document(&doc_id)
                .and_then(|document| document.log().by_seq(result.seq).cloned())
            {
                value["atom"] = json!(appended);
            }
            let origin = request_origin(state, request);
            let value = rewrite_blob_urls(
                value,
                &doc_id,
                request.token().as_deref(),
                origin.as_deref(),
            );
            state.record_derived_blobs(&value, &doc_id);
            Response::json(200, &value)
        }
        Err(error) => Response::from_error(&error),
    }
}

fn method_not_allowed(request: &Request, allow: &str) -> Response {
    Response::json(
        405,
        &json!({
            "ok": false,
            "error_code": "invalid_argument",
            "retryable": false,
            "context": {"detail": format!("{} 不允许 {}", request.path, request.method.as_str())},
        }),
    )
    .with_header("Allow", allow)
}

fn internal(detail: &str) -> Response {
    Response::json(
        500,
        &json!({
            "ok": false,
            "error_code": "internal_error",
            "retryable": true,
            "context": { "detail": detail },
        }),
    )
}

fn origin_is_acceptable(origin: &str, request: &Request) -> bool {
    let host_of = |value: &str| -> Option<String> {
        let after_scheme = value.split("://").nth(1).unwrap_or(value);
        let authority = after_scheme.split('/').next().unwrap_or("");
        let host = authority
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(authority);
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            None
        } else {
            Some(host.to_owned())
        }
    };
    let Some(origin_host) = host_of(origin) else {
        return false;
    };
    let loopback = origin_host.eq_ignore_ascii_case("localhost")
        || origin_host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if loopback {
        return true;
    }
    match request.header("host").and_then(host_of) {
        Some(request_host) => request_host == origin_host,
        None => false,
    }
}

fn handle_websocket(
    state: Arc<ServerState>,
    request: Request,
    mut writer: TcpStream,
    mut reader: BufReader<TcpStream>,
) -> std::io::Result<()> {
    if let Some(origin) = request.header("origin") {
        if !origin_is_acceptable(origin, &request) {
            return Response::from_error(&YanshiError::new(
                ErrorCode::PermissionDenied,
                ErrorContext::detail(format!(
                    "拒绝来自 {origin} 的 WebSocket 升级：跨站连接会把画布暴露给别的网页。                     同源（或本机）页面可正常连接；非浏览器客户端不带 Origin 也会放行"
                )),
            ))
            .write(&mut writer, false);
        }
    }
    let key = request
        .header("sec-websocket-key")
        .unwrap_or_default()
        .to_owned();
    if !is_valid_client_key(&key) {
        return Response::from_error(&YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("非法 Sec-WebSocket-Key"),
        ))
        .write(&mut writer, false);
    }
    let doc_id = match doc_param(&request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response.write(&mut writer, false),
    };
    let principal = match authorize(&state, &request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response.write(&mut writer, false),
    };

    let accept = accept_key(&key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    writer.write_all(handshake.as_bytes())?;
    writer.flush()?;
    writer.set_nodelay(true).ok();
    writer
        .set_write_timeout(Some(std::time::Duration::from_secs(10)))
        .ok();

    let session = format!("session:ws:{}", yanshi_core::Ulid::new().encode());
    let subscriber = {
        let Ok(mut workspace) = state.workspace.write() else {
            return Ok(());
        };
        if workspace.document(&doc_id).is_none() {
            let spec = NewDocument::new(doc_id.clone(), state.options.width, state.options.height);
            if workspace
                .open_or_create(spec, &principal.actor, &session)
                .is_err()
            {
                return Ok(());
            }
        }
        match workspace.document_mut(&doc_id) {
            Ok(document) => document.subscribe(&session, PushChannel::WebSocket),
            Err(_) => return Ok(()),
        }
    };

    let subscriber_cell = Arc::new(std::sync::atomic::AtomicU64::new(subscriber));
    let push_subscriber = Arc::clone(&subscriber_cell);
    let closed = Arc::new(AtomicBool::new(false));
    let write_stream = Arc::new(Mutex::new(writer.try_clone()?));

    let push_state = Arc::clone(&state);
    let push_closed = Arc::clone(&closed);
    let push_writer = Arc::clone(&write_stream);
    let push_doc = doc_id.clone();
    let mut watch_tail = if state.options.watch {
        state.options.root.clone().map(|root| {
            let log = root.join("docs").join(push_doc.clone()).join("atoms.jsonl");
            let head = state
                .workspace
                .write()
                .ok()
                .and_then(|mut workspace| {
                    workspace
                        .document_mut(&push_doc)
                        .ok()
                        .map(|document| document.head_seq())
                })
                .unwrap_or(0);
            yanshi_core::watch::TailFollower::new_after(&log, head)
        })
    } else {
        None
    };
    let interval = Duration::from_millis(state.options.push_interval_ms.max(5));
    let ping_interval = Duration::from_secs(30);
    let pusher = thread::spawn(move || {
        let mut last_ping = std::time::Instant::now();
        while !push_closed.load(Ordering::SeqCst) && !push_state.shutdown.load(Ordering::SeqCst) {
            thread::sleep(interval);
            if last_ping.elapsed() >= ping_interval {
                last_ping = std::time::Instant::now();
                if let Ok(mut stream) = push_writer.lock() {
                    if write_frame(&mut *stream, &Frame::ping(b"hb".to_vec())).is_err() {
                        push_closed.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
            if let Some(tail) = watch_tail.as_mut() {
                match tail.poll() {
                    Err(error) => {
                        eprintln!(
                            "yanshi-serve --watch: 轮询 {push_doc}/atoms.jsonl 失败: {error}"
                        );
                    }
                    Ok(polled) => {
                        if !polled.atoms.is_empty() || polled.skipped > 0 {
                            if polled.skipped > 0 {
                                eprintln!(
                                    "yanshi-serve --watch: 跳过 {} 条坏行（{push_doc}/atoms.jsonl）⇒ 重载文档以对齐磁盘",
                                    polled.skipped
                                );
                            }
                            if let Ok(mut workspace) = push_state.workspace.write() {
                                if let Err(error) = workspace.reload_document(&push_doc) {
                                    eprintln!(
                                        "yanshi-serve --watch: 重载 {push_doc} 失败: {error}"
                                    );
                                } else if let Ok(document) = workspace.document_mut(&push_doc) {
                                    let fresh =
                                        document.subscribe(&session, PushChannel::WebSocket);
                                    push_subscriber
                                        .store(fresh, std::sync::atomic::Ordering::SeqCst);
                                    for atom in &polled.atoms {
                                        document.broadcaster_mut().publish_atom(atom);
                                    }
                                } else {
                                    eprintln!(
                                        "yanshi-serve --watch: 重载后取不到文档 {push_doc}（可能已被删除）"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            let (events, overflowed) = {
                let Ok(mut workspace) = push_state.workspace.write() else {
                    break;
                };
                let Ok(document) = workspace.document_mut(&push_doc) else {
                    break;
                };
                let subscriber = push_subscriber.load(std::sync::atomic::Ordering::SeqCst);
                let events = document.broadcaster_mut().drain(subscriber);
                let overflowed = document.broadcaster_mut().take_overflowed(subscriber);
                (events, overflowed)
            };
            if overflowed {
                push_closed.store(true, Ordering::SeqCst);
                break;
            }
            if events.is_empty() {
                continue;
            }
            for event in events {
                let payload = json!({"type": "event", "event": event}).to_string();
                let Ok(mut stream) = push_writer.lock() else {
                    push_closed.store(true, Ordering::SeqCst);
                    break;
                };
                if write_frame(&mut *stream, &Frame::text(payload)).is_err() {
                    push_closed.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }
        if let Ok(stream) = push_writer.lock() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });

    loop {
        if state.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let message = match read_message(&mut reader, &mut writer) {
            Ok(message) => message,
            Err(_) => break,
        };
        let Some((opcode, payload)) = message else {
            break;
        };
        if opcode == OpCode::Close {
            break;
        }
        let Ok(text) = String::from_utf8(payload) else {
            break;
        };
        let Ok(request_value) = serde_json::from_str::<Value>(&text) else {
            let _ = send_json(
                &write_stream,
                &json!({"type": "error", "error": {"code": "invalid_argument", "message": "消息不是 JSON"}}),
            );
            continue;
        };
        handle_ws_message(
            &state,
            &write_stream,
            &doc_id,
            &principal.actor,
            principal.role,
            subscriber_cell.load(std::sync::atomic::Ordering::SeqCst),
            &request_value,
        );
    }

    closed.store(true, Ordering::SeqCst);
    let _ = pusher.join();
    if let Ok(mut workspace) = state.workspace.write() {
        if let Ok(document) = workspace.document_mut(&doc_id) {
            document
                .broadcaster_mut()
                .unsubscribe(subscriber_cell.load(std::sync::atomic::Ordering::SeqCst));
        }
    }
    Ok(())
}

fn handle_ws_message(
    state: &Arc<ServerState>,
    write_stream: &Arc<Mutex<TcpStream>>,
    doc_id: &str,
    actor: &str,
    role: Role,
    subscriber: u64,
    message: &Value,
) {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "ping" => {
            let _ = send_json(write_stream, &json!({"type": "pong"}));
        }
        "subscribe" => {
            let viewport = message.get("viewport").and_then(Bbox::from_value);
            let zoom = message.get("zoom").and_then(Value::as_f64).unwrap_or(1.0);
            let applied = state
                .workspace
                .write()
                .ok()
                .and_then(|mut workspace| {
                    workspace.document_mut(doc_id).ok().map(|document| {
                        let applied = document
                            .broadcaster_mut()
                            .set_viewport(subscriber, viewport, zoom);
                        if let Some(union) = document.broadcaster().viewport_union() {
                            let _ = document.evict_cache_outside(&union);
                        }
                        applied
                    })
                })
                .unwrap_or(false);
            let _ = send_json(
                write_stream,
                &json!({
                    "type": "subscribed",
                    "doc_id": doc_id,
                    "viewport": message.get("viewport"),
                    "zoom": zoom,
                    "applied": applied,
                }),
            );
        }
        "tool" | "call" => {
            let request_id = message.get("request_id").cloned().unwrap_or(Value::Null);
            let name = message.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = message
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = {
                match control_plane(state, role, doc_id, name, &arguments) {
                    Some((_, value)) => value,
                    None => {
                        let Ok(mut workspace) = state.workspace.write() else {
                            let _ = send_json(
                                write_stream,
                                &json!({"type": "error", "request_id": request_id,
                                        "error": {"code": "resource_exhausted", "message": "工作区锁中毒"}}),
                            );
                            return;
                        };
                        let mut context =
                            ToolContext::new(&mut workspace, doc_id, actor, "session:ws")
                                .with_owner(matches!(role, Role::Owner))
                                .with_role(role)
                                .with_wait_for_render(true, 500);
                        state.registry.call(&mut context, name, &arguments)
                    }
                }
            };
            let result =
                rewrite_blob_urls_value(state, result, doc_id, state.options.rewrite_blob_urls);
            let _ = send_json(
                write_stream,
                &json!({"type": "ack", "request_id": request_id, "result": result}),
            );
        }
        other => {
            let _ = send_json(
                write_stream,
                &json!({"type": "error", "error": {"code": "invalid_argument", "message": format!("未知消息类型 {other}")}}),
            );
        }
    }
}

fn rewrite_blob_urls_value(
    state: &ServerState,
    value: Value,
    doc_id: &str,
    rewrite: bool,
) -> Value {
    if rewrite {
        let value = rewrite_blob_urls(value, doc_id, None, None);
        state.record_derived_blobs(&value, doc_id);
        value
    } else {
        value
    }
}

fn send_json(stream: &Arc<Mutex<TcpStream>>, value: &Value) -> std::io::Result<()> {
    let Ok(mut stream) = stream.lock() else {
        return Ok(());
    };
    write_frame(&mut *stream, &Frame::text(value.to_string()))
}

/// 事件类型名（测试与日志用）。
pub fn event_kind(event: &yanshi_server::BroadcastEvent) -> &'static str {
    match event {
        yanshi_server::BroadcastEvent::Atom { .. } => "atom",
        yanshi_server::BroadcastEvent::Tiles { .. } => "tiles",
        yanshi_server::BroadcastEvent::Thumbnail { .. } => "thumbnail",
        yanshi_server::BroadcastEvent::JobFinished { .. } => "job_finished",
        yanshi_server::BroadcastEvent::Annotation { .. } => "annotation",
        yanshi_server::BroadcastEvent::Presence { .. } => "presence",
    }
}

/// 便于测试：把响应体解析成 JSON。
pub fn body_json(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap_or(Value::Null)
}

/// 便于测试与文档：路由表。
pub fn routes() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([
        ("GET /health", "存活与统计"),
        ("GET /", "最小 Web 查看器"),
        ("GET /api/documents", "文档列表（仅元数据）"),
        (
            "POST /api/documents",
            "打开/新建文档并返回 capability token",
        ),
        ("GET /api/documents/{id}", "文档摘要（需 token）"),
        (
            "POST /api/documents/{id}/close",
            "关闭内存中文档（保留磁盘数据，需 token）",
        ),
        (
            "DELETE /api/documents/{id}",
            "永久删除文档（需 Owner token 与 ?confirm=<id>）",
        ),
        ("POST /api/tools/{name}?doc=", "工具调用（需 token）"),
        (
            "GET /api/tools/{name}",
            "工具详情（完整参数面与示例，与 yanshi_help 的 names 模式一致）",
        ),
        ("POST /api/tools", "工具调用（body 里带 tool）"),
        (
            "GET /api/diagnostics?doc=",
            "诊断包（zip：构建/配置/文档元数据/原子尾部/stderr 环形缓冲/渲染告警/耗时/缩略图，需 token）",
        ),
        ("GET /api/blob/{hash}?doc=", "取回 CAS 中的 PNG（需 token）"),
        (
            "POST /api/atoms?doc=",
            "客户端自带 ULID 的原子提交（12.2 幂等，需 token）",
        ),
        (
            "GET /api/atoms?doc=&since=",
            "完整原子读取（客户端本地折叠，需 token）",
        ),
        ("GET /wasm/{file}", "WASM 计算内核产物（js/wasm）"),
        (
            "GET /assets-index.json",
            "资产索引（palette/texture/brush/medium 的 name+bytes）",
        ),
        ("GET /brand/{file}", "品牌资源（SVG 与预渲染 PNG）"),
        ("GET /favicon.svg", "站点图标（SVG / PNG / ICO）"),
        ("GET /ws?doc=&token=", "WebSocket 升级与推送（需 token）"),
        ("GET /api/effects", "效果与滤镜目录（含参数默认值）"),
        ("POST /api/documents/import", "导入工程包或外部文档（需 token）"),
        ("GET /brushes/{file}", "笔刷预设资源（*.myb，兼容 PWA 重命名与 URL 编码）"),
        ("GET /manifest.webmanifest", "PWA 应用清单"),
        ("GET /service-worker.js", "PWA 离线缓存 Service Worker"),
        ("GET /icons/{file}", "PWA 应用图标（SVG / PNG）"),
        ("GET /i18n.js", "查看器九语言词表"),
        ("GET /api-local.js", "查看器本地/离线 API 适配层"),
        ("GET /store.js", "查看器本地持久化存储层"),
        ("GET /brush-local.js", "查看器本地笔刷引擎封装"),
    ])
}

/// 便于工具层：`Role` 是否允许跨 actor revert（12.5）。
pub fn owner_from_role(role: Role) -> bool {
    role.can_revert_others()
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod server_tests;
