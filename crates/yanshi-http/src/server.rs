//! HTTP 路由与 WebSocket 会话（设计文档 3 章协议、6.8 广播、10 章工具、12.7 鉴权）。
//!
//! 线程模型：一个 accept 循环 + 每连接一个线程（上限可配）；WebSocket 连接额外起一个
//! 推送线程，按 6.8 的边界把控制流（全部原子元数据）与视口内的数据流（tile/缩略图）
//! 发给浏览器。
//!
//! 路由：
//!
//! | 方法 | 路径 | 鉴权 | 说明 |
//! |---|---|---|---|
//! | GET | `/health` | 无 | 存活与统计 |
//! | GET | `/` | 无 | 最小 Web 查看器 |
//! | GET | `/api/documents` | 无 | 文档列表（仅元数据） |
//! | POST | `/api/documents` | 无 | 打开/新建文档，返回 capability token 与 URL |
//! | GET | `/api/documents/{id}` | token | 文档摘要 |
//! | GET | `/api/diagnostics?doc=..` | token | 诊断包（zip，两面的采集实现同一份）|
//! | POST | `/api/tools/{name}?doc=..` | token | 工具调用（10.1 / 5.7） |
//! | GET | `/api/blob/{hash}?doc=..` | token | 取回 CAS 中的 PNG |
//! | GET | `/ws?doc=..` | token | WebSocket 升级与推送 |

use std::collections::BTreeMap;
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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

/// **★ 本次进程的 GPU 模式 ✓ ★**（第 606 轮 ✓）：**auto（默认）｜on｜off**。
/// **∴ 它只记录请求的模式 ✗**；**实际后端见 `/health` 的 `render_backend`** ✓。
/// **∴ 二者分离 ⇒ "要求 GPU 但实际用 CPU" 一眼可见 ✗，不会被掩盖 ✓**。
static GPU_MODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// **blob 引用集缓存**的类型别名 ✓（审计 P1 存量 5.5）：
/// `(doc_id, head_seq) ⇒ 该文档日志引用的全部 blob`；只为压平 `clippy::type_complexity` ✓。
type BlobRootsCache = std::collections::HashMap<
    (String, u64),
    Arc<std::collections::BTreeSet<yanshi_core::BlobHash>>,
>;

/// **★ `--cache-bust` 的运行时后缀 ✗ ★**（第 408 轮 ✓；**用户提的测试手段 ✓）。
///
/// **∴ 为什么用 `OnceLock` ✗**：**SW 路由**拿不到 `HttpOptions`**✗
///   ⇒ **∴ 所以**在 `serve()` 里**存一次**✗ ⇒ **∴ 路由**读它** ✓
///     （**∴ 与** `GPU_MODE` **同一套写法** ✓）
static CACHE_BUST: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// **算 SW 缓存名里的后缀** ✓（**空 = 不加后缀** ✓）。
///
/// **∴ 空串的含义 ✗**：**用户传了 `--cache-bust` **但没给值**✗
///   ⇒ **∴ 于是**取**当前时间**当后缀**✗ ⇒ **∴ 每次启动**都不同** ✓ ★**** ✓✓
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
    ///
    /// **语义** ✓（用户 2026-10-15 裁定）：别的进程直接往原子日志追加的内容，也要**看得见** ✓
    /// （serve 侧的落点是**推给已连接的 WS 客户端** ✓）。**增量解析** ✓；冲突**最后写赢** ✓；
    /// **不监视 blob** ✗。**落地** ✓：推送线程每拍轮询 ⇒ 前进 ⇒ 重载该文档 ⇒
    /// **照 `document.rs:869` 的用法** `broadcaster_mut().publish_atom(atom)` ✓
    /// ⇒ ⇒ 推送线程下一拍自然把它发出去 ✓（**不新写发送逻辑** ✗）。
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
    ///
    /// **为什么与介质同类** ✓：它们都是**发行物的一部分** ✓ ⇒ 由命令行指定 ✓、
    /// 由 `yanshi.sh` 按包内位置传进来 ✓（解包到哪都能跑 ✓）。
    /// 与"工作区缓存"（`<root>/<种类>/` ✓）**并存** ✓：内置的开箱就有 ✓，缓存是用户后导入或抓的 ✓。
    ///
    /// **⚠️ 这段注释原先写的是"内置纹理目录"** ✗ —— 字段改名成"资产根目录"之后注释没跟着改 ✓
    /// ⇒ 后来的人会以为这里**只**管纹理 ✓（实际它同时管 `brushes` / `palettes` ✓）。
    pub assets_dir: Option<PathBuf>,
    /// **这条路径是不是用户真的给过的** ✓（`--assets-dir` / `YANSHI_ASSETS_DIR` ✓，不是缺省 `"assets"` ✓）：
    /// 缺省值即使在当前目录存在但缺 `brushes/` / `textures/` 子目录，也**不**触发
    /// `resolve_assets_dir` 的 loud 分支，而是走回退链 —— 否则在 `crates/yanshi-http/` 这类
    /// 自带 `assets/`（放 js/css）但无资产子目录的目录里按缺省启动会被误杀 ✓
    ///（`asset_paths_survive_foreign_cwd` 的红灯就是这么来的 ✓）。
    pub assets_dir_explicit: bool,
    /// **★ 导出静态页 ✓ ★**（第 636 轮 ✓；**部署矩阵 §14.18 ✓**）：**给了路径 ⇒ 把
    /// `viewer::page_with_read_tools()` 生成的那一份 HTML 写进文件并退出 ✗**
    /// ⇒ **∴ 于是**PWA 可以**同步同一份页面 ✗**（**不手写第二份 ⇒ 不分叉 ✓**）。
    /// **★ 一传就让所有缓存失效 ✗ ★**（第 408 轮 ✓；**用户提的测试手段 ✓）：
    ///
    /// **∴ 用途 ✗**：**定位「**改了代码却看不出变化**」这类问题** ✓ ——
    ///   **∴ 传 `--cache-bust`（**不带值 ✓）⇒ 服务端**每次启动**生成一个**唯一后缀** ✓
    ///     ⇒ **∴ 于是** SW 的缓存名 `yanshi-shell-<BUILD_ID>-<后缀>` **每次都不同** ✓
    ///       ⇒ **∴ 浏览器**必然**重新预缓存 ⇒ **看到的一定是新代码** ✓ ★**** ✓✓
    ///   **∴ 传 `--cache-bust=<token>` ✗** ⇒ **用**你给的那个 token** ✓
    ///     （**∴ 便于**多次运行**复用同一个** ✓）
    ///
    /// **∴ 代价（**两面 ✓）★**：**每次启动**都重装外壳**✗ ⇒ **∴ 首次加载**变慢** ✓
    ///   ⇒ **∴ 所以**它**只该用于**开发／排查**✗，**不该**进生产** ✓
    pub cache_bust: Option<String>,
    /// **把 `viewer::page_with_read_tools()` 生成的那一份 HTML 写进文件并退出** ✓
    /// ⇒ **∴ 于是** PWA 可以**同步同一份页面**（**不手写第二份 ⇒ 不分叉 ✓**）。
    pub export_viewer_html: Option<std::path::PathBuf>,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8080".to_owned(),
            root: None,
            doc_id: "default".to_owned(),
            width: 1024,
            height: 1024,
            // Web 查看器/人类客户端的缺省工具组。
            //
            // 「**未知工具 begin_changeset（当前 profile 未启用或不存在）**」✗ ——
            // **界面做了、工具没放行**，正是本项目"内核/工具先行"纪律要防的事。
            // `Changeset` 在现行常用集里，这一类回归不会重演（有测试钉死）。
            //
            // **现行口径（Wang 2026-10-24 裁定）**：「增加一个 default 作为和 ALL 区分，
            // ALL 包含系统所有功能和工具，default 只包含常用的」⇒ 缺省 = `Profile::DEFAULT`
            // （Core/History/Changeset/Retouch/Annotation/Collab/Conflict/Structure + Photo），
            // **不再**与 `--profile all`（= `IMPLEMENTED` 全量）同义。
            // **三层加回（Wang 2026-10-24 期 1 尾单裁定）**：`Annotation` / `Collab` /
            // `Conflict` 初版不在常用集里，已知代价曾在此明示（查看器的评论/批注/冲突
            // 面板在缺省会话下会报「未知工具」）；Wang 判定这些面板属必备面、裁定三层
            // 加回常用集，代价随之消除——与上面 `Changeset` 的历史教训同源：面板在、
            // 工具就要在缺省里放行（守卫见本文件缺省测试）。
            // `Semantic` 仍按既定裁定只预留不开发。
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
                // **∴ `/health` 会如实报出 `gpu_mode` 与 `render_backend` ✗ ⇒ 不撒谎 ✓**。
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
                    //     ⇒ **∴ 而**渲染在 `yanshi-render`** ✓
                    yanshi_render::set_gpu_disabled(mode == "off");
                    let _ = GPU_MODE.set(mode);
                }
                "--doc" => options.doc_id = value_of("--doc")?,
                "--watch" => options.watch = true,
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
           --bind <addr>      监听地址（缺省 127.0.0.1:8080）\n\
           --root <dir>       持久化根目录（缺省纯内存）\n\
           --doc <id>         默认文档 id（缺省 default）\n\
           --watch            监视 --root/docs/*/atoms.jsonl；别的进程追加的原子也**推**给 WS 客户端\n\
                              （**缺省关**；增量解析，冲突最后写赢；不监视 blob）\n\
           --width <n>        自动创建文档的宽（缺省 1024）\n\
           --height <n>       自动创建文档的高（缺省 1024）\n\
           --profile <list>   启用工具组，逗号分隔，可选：all,core,history,changeset,retouch,semantic,conflict,annotation,collab,structure,oil,watercolor,sketch,ink,pastel,photo,svg,study\n\
                              （all = 全部已实现的组，即除 semantic 外；photo/svg 为白名单工作面预设，单独点名时按白名单收窄）\n\
                              （缺省 = default 常用集：core,history,changeset,retouch,annotation,collab,conflict,structure,photo；semantic 组按既定裁定只预留不开发）\n\
           --wasm-dir <dir>   WASM 计算内核产物目录（缺省 crates/yanshi-wasm/pkg）
           --assets-dir <dir> 资产目录（缺省 assets；也可设 YANSHI_ASSETS_DIR 环境变量；--no-assets 显式不要资产）\n\
--medium-dir <dir> 介质插件目录（缺省 assets/mediums；发布包里在 share/yanshi/mediums）\n\
           --no-wasm          不提供浏览器端 WASM 计算内核（查看器退化为服务端渲染）\n\
           --brand-dir <dir>  品牌资源目录（缺省 assets/brand）\n\
           --no-brand         不提供品牌资源（favicon/logo）\n\
           ★ --cache-bust[=<token>] ★ 附一个唯一后缀到 SW 缓存名 ⇒ 客户端必然重装外壳 ⇒
                              「改了代码却看不出变化」不再可能（不给 token ⇒ 用启动时间；测试用）
                              ⚠ token 只能用**等号**给：`--cache-bust=abc` ✓；
                              `--cache-bust abc` ✗ 会被当成未知参数（外部复测 QY-D06 ✓）
           --help             显示帮助\n\
         \n\
         打开 http://127.0.0.1:8080/ 使用最小 Web 查看器（URL 中的 token 即文档 capability）。\n"
    }
}

/// 共享服务状态。
pub struct ServerState {
    /// 工作区。
    pub workspace: Mutex<Workspace>,
    /// **在飞变更操作登记表** ✓（外部测试报告 P1）。
    ///
    /// **与 `Workspace` 里那份是同一张表** ✓（`Arc` 克隆 ✓），但它**不经过工作区锁** ✓ ——
    /// 长操作正持着那把锁 ✓，所以"忙不忙 / 取消 / 观察"必须在**取锁之前**回答 ✓，
    /// 否则第二个请求会排队等到长操作结束 ✗（正是报告里的现象 ✓）。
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
    /// `(doc_id, head_seq) ⇒ 该文档日志引用的全部 blob`；只为压平 `clippy::type_complexity` ✓。
    pub blob_roots_cache: Mutex<BlobRootsCache>,
    /// **派生 blob 登记表** ✓（审计 P1 存量 5.5）：`hash ⇒ 产出它的文档`。
    ///
    /// 导出包／预览 PNG 这类**由某文档会话当场产出**的 blob 不在原子日志里 ✓
    /// ⇒ 改写 `yanshi://blob/<hash>` 时登记 ✓，读回时按「产出文档」放行 ✓
    /// —— 否则浏览器导出下载会被引用集检查误伤 ✓。
    /// 有界（4096 条，超出整体清空）：登记表只服务「当场下载」流 ✓。
    pub derived_blobs: Mutex<std::collections::HashMap<String, String>>,
}

impl std::fmt::Debug for ServerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerState")
            .field(
                "documents",
                &self.workspace.lock().map(|w| w.len()).unwrap_or(0),
            )
            .field("requests", &self.requests.load(Ordering::Relaxed))
            .finish()
    }
}

impl ServerState {
    /// **blob 是否被指定文档的日志引用** ✓（审计 P1 存量 5.5；调用方必须持工作区锁 ✓）。
    ///
    /// 引用集按 `(doc_id, head_seq)` 缓存 ✓：文档一提交 head_seq 即变 ⇒ 缓存键失效 ✓；
    /// 大文档的全日志扫描（O(原子数) ✓）只在**每个文档版本第一次 blob 读**时发生 ✓
    /// —— tile/位图的成批拉取发生在两次提交之间 ⇒ 缓存命中 ✓。
    /// 文档未打开 ⇒ 不引用 ✓（保守 ✓）。
    fn blob_referenced(
        &self,
        workspace: &Workspace,
        doc_id: &str,
        hash: &yanshi_core::BlobHash,
    ) -> bool {
        let Some(document) = workspace.document(doc_id) else {
            return false;
        };
        let key = (doc_id.to_owned(), document.head_seq());
        if let Ok(cache) = self.blob_roots_cache.lock() {
            if let Some(roots) = cache.get(&key) {
                return roots.contains(hash);
            }
        }
        let roots = Arc::new(document.log().blob_roots());
        if let Ok(mut cache) = self.blob_roots_cache.lock() {
            if cache.len() >= 32 {
                cache.clear();
            }
            cache.insert(key, Arc::clone(&roots));
        }
        roots.contains(hash)
    }

    /// **登记工具响应里的派生 blob** ✓（审计 P1 存量 5.5 的派生产物通道 ✓）。
    ///
    /// 两个形状都认 ✓：① 改写后 URL 的 `/api/blob/<hash>`（导出包／预览 ✓）；
    /// ② `blob_hash` 字段值（`put_blob` 等工具刚存入 CAS 的产物 ✓ —— 它不在
    /// 原子日志里 ✓，不登记的话调用方回头读回会被引用集闸误伤 ✓）。
    /// 这些 hash 都是**本次会话的文档**当场产出 ⇒ 产出文档有权读回 ✓。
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
            if registry.len() >= 4096 {
                registry.clear();
            }
            registry.insert(hash_hex.to_ascii_lowercase(), doc_id.to_owned());
        }
    }

    /// **hash 是否是 `doc_id` 当场产出的派生 blob** ✓（与 [`Self::record_derived_blobs`] 配对 ✓）。
    fn derived_for_doc(&self, hash_hex: &str, doc_id: &str) -> bool {
        self.derived_blobs
            .lock()
            .map(|registry| {
                registry
                    .get(&hash_hex.to_ascii_lowercase())
                    .map(|produced_by| produced_by == doc_id)
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }
}

/// 从（改写后的）工具响应里收集派生 blob 的 hash ✓（[`ServerState::record_derived_blobs`] 用 ✓）。
///
/// 两个形状 ✓：`/api/blob/<hash>?…` URL ✓ ＋ `"blob_hash": "<hash>"` 字段值 ✓
///（后者是 put_blob 一族工具的回显形状 ✓）。跨文档风险为零：这些值只出现在
/// **授权过的工具调用响应里** ✓（跨文档工具已在 P2-N1 的作用域闸被拒 ✓）。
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
        // 触发一次连接以唤醒 accept。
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
///
/// **放在这里** ✓：`--version` 与健康接口**共用同一个字符串** ✓ ⇒ 两边永远一致 ✓（否则又会出现
/// "`--version` 说的和接口说的不一样"✗ 这种最让人怀疑自己眼睛的问题 ✓）。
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
    //   工具层走 `resolve_assets_dir` ⇒ 换工作目录启动也找得到资产 ✓；
    //   而 `GET /brand/*`、`/brush-previews/*`、`/textures/*`、`/fonts/*` **直接读**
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
        Some(root) => match Workspace::with_file_store(root.clone(), settings.clone()) {
            Ok(workspace) => workspace,
            Err(err) if err.code == yanshi_core::ErrorCode::Conflict => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::ResourceBusy,
                    format!("yanshi-serve 启动失败：{err}"),
                ));
            }
            Err(_) => Workspace::in_memory(settings),
        },
        None => Workspace::in_memory(settings),
    }
    // **内置纹理目录接进工具层** ✓ ⇒ `list_textures` 会同时报内置与缓存 ✓，
    // 而 MCP 与查看器**都**经工具层 ✓ ⇒ 两边一致 ✓（用户那条硬要求 ✓）。
    .with_assets_dir(assets_resolved);
    // 以及"这是哪个 commit"——都从这一刻起进环形缓冲 ✓，随诊断包一起交出去 ✓。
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
        workspace: Mutex::new(workspace),
        inflight,
        registry,
        options: options.clone(),
        started_at: yanshi_core::now_ms(),
        requests: AtomicU64::new(0),
        connections: AtomicUsize::new(0),
        shutdown: AtomicBool::new(false),
        blob_roots_cache: Mutex::new(std::collections::HashMap::new()),
        derived_blobs: Mutex::new(std::collections::HashMap::new()),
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
            if accept_state.connections.load(Ordering::SeqCst)
                >= accept_state.options.max_connections
            {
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
            accept_state.connections.fetch_add(1, Ordering::SeqCst);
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
    // 空闲 30s 视为断开，避免长期占着线程（keep-alive 连接会复用到客户端关闭为止）。
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .ok();
    // 第 65 个 `GET /health` 必须在写超时窗口内拿到 200（旧行为：永久 503）。
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(10)))
        .ok();
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    // HTTP/1.1 keep-alive：一条连接上顺序处理多个请求。
    // 曾经这里只处理一个请求却回了 `Connection: keep-alive`，浏览器复用连接后拿到已关闭的
    // socket，表现为随机的 `TypeError: Failed to fetch`（缩略图刷新时尤其明显）。
    loop {
        let Some(request) = Request::read(&mut reader)? else {
            return Ok(());
        };
        state.requests.fetch_add(1, Ordering::Relaxed);
        if request.is_websocket_upgrade() {
            //
            writer.set_read_timeout(None).ok();
            return handle_websocket(state, request, writer, reader);
        }
        let keep_alive = !request
            .header("connection")
            .map(|value| value.eq_ignore_ascii_case("close"))
            .unwrap_or(false);
        // HEAD 按 GET 路由，但只回头部：此前直接返回 405，连自己的诊断脚本都被误导过。
        let is_head = request.method == yanshi_http_method_head();
        let response = if is_head {
            let mut get_like = request.clone();
            get_like.method = yanshi_http_method_get();
            route(&state, &get_like)
        } else {
            route(&state, &request)
        };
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

/// `Method::Head`（避免在文件顶部再引入一次 `Method` 名称）。
fn yanshi_http_method_head() -> crate::http::Method {
    crate::http::Method::Head
}

/// `Method::Get`。
fn yanshi_http_method_get() -> crate::http::Method {
    crate::http::Method::Get
}

/// 把 `strip_prefix` 取到的**资源路径段**做**百分号解码**（路径语义，见 [`crate::http::percent_decode_path`]）。
///
/// **为什么必须解码**（真实 bug）：九支随仓库发布的笔刷名字里带 `#`
///（`8B_Pencil#1.myb` / `arrow#1.myb` / `Fan#1.myb` / `Flat2#1.myb` / `Fountain_SF#1.myb` /
/// `Fount-offset#1.myb` / `HalfTone#1.myb` / `HalfToneCMY#1.myb` / `Round#1.myb`）。
/// `#` 在 URL 里是**片段起点** ⇒ 浏览器根本不会把它发出去（查看器已改成编成 `%23`），
/// 服务端若不解码，就会去找一个字面名为 `8B_Pencil%231.myb` 的文件 ⇒ 九支笔刷**全都取不到**。
/// `%`（`100%_Opaque.myb`）与 `+`（`blend+paint.myb`）是同一类字符。
///
/// **解码在守卫之前，且不放宽任何一条**：各资源处理器拿到的是**解码后**的名字，
/// 它自己的守卫（拒 `..`、`/`、`\\`、扩展名不符）**一字未改**地作用其上
/// ⇒ `%2e%2e` 会被还原成 `..` 并被同一条规则拒掉，即**解码只会让守卫更严**
///（以前 `%2e%2e` 只是个碰不到任何文件的字面名）。反过来，任何能经解码得到的名字，
/// 本来就能用**原始字节**直接写进请求行（HTTP 请求目标是原样字符串，服务端不做路径归一化）
/// ⇒ **解码不会引入新的穿越路径**。
/// 用**路径版**解码器（`+` 保持字面），否则 `blend%2Bpaint.myb` 会被解成 `blend paint.myb`。
fn decode_asset_segment(file: &str) -> String {
    crate::http::percent_decode_path(file)
}

/// 路由（`Request` → `Response`）。
pub fn route(state: &ServerState, request: &Request) -> Response {
    let trimmed = request.path.trim_end_matches('/');
    let path = if trimmed.is_empty() { "/" } else { trimmed };
    let method = request.method.as_str();

    if path == "/health" {
        return match method {
            "GET" => health(state, request),
            _ => method_not_allowed(request, "GET"),
        };
    }
    // 效果目录（只读）：给查看器/客户端列出**内核支持**的调整与滤镜名。
    // 设计未规定该端点（10.2 只规定了工具），属于查看器所需的只读支撑接口，已记录在实现说明。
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
            // 页面与 WASM 内核必须**同版本**：页面改动后若被缓存，会出现
            // 「新页面 + 旧内核」的方法缺失（本次报告的真实缺陷就是这种组合）。
            // 因此页面也必须 no-cache，让普通刷新即可拿到新版本。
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
    //
    if path == "/api/documents/import" {
        return match method {
            "POST" => import_document(state, request),
            _ => method_not_allowed(request, "POST"),
        };
    }
    if path == "/api/tools" {
        return match method {
            // **`GET /api/tools` = 工具清单** ✓（本轮补 ✓）。
            //
            // **为什么必须有** ✗：外部绘画 agent 实测——HTTP 侧**没有**任何工具清单 ✓、
            // 而同一个引擎的 MCP `tools/list` **明明有**全部工具的清单 ✓
            // （两级帮助：清单只发一句话摘要 + 裁剪版参数面，完整契约走 `yanshi_help` 或
            // `GET /api/tools/{name}`。）
            "GET" => match tools_list_query(request) {
                Ok(query) => Response::json(200, &state.registry.tools_list_filtered(&query)),
                Err(response) => response,
            },
            "POST" => tool_route(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    // **诊断包** ✓（P0 事故复盘：事发时柜台是空的 ✗）—— 采集实现与 MCP 工具**同一份** ✓
    if path == "/api/diagnostics" {
        return match method {
            "GET" => diagnostics_route(state, request),
            _ => method_not_allowed(request, "GET"),
        };
    }
    if path == "/api/blob" {
        return match method {
            "GET" => blob_route(state, request),
            // 上传（设计 6.3「blob 先行」）：客户端先传字节，再提交引用它的原子。
            // `import_image` 这类工具要求 blob 已存在（悬空引用会被 12.2 的校验拒绝）。
            "POST" => blob_upload(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    if path == "/api/atoms" {
        return match method {
            // 客户端自带 ULID 的原子提交（12.2 幂等与重试安全）。
            "POST" => atom_submit(state, request),
            // 完整原子读取：WASM 客户端据此本地折叠（`get_log` 只给元数据）。
            "GET" => atom_list(state, request),
            _ => method_not_allowed(request, "GET, POST"),
        };
    }
    // 必须**在服务端生成**：它原来只由 `scripts/pwa-sync-viewer.mjs` 写进 `web/`，
    if path == "/assets-index.json" {
        return match method {
            "GET" => assets_index(state),
            _ => method_not_allowed(request, "GET"),
        };
    }
    // **下列资源路由都先做路径段百分号解码**（`decode_asset_segment`）：
    // 它必须在各处理器自己的白名单/穿越守卫**之前**，且只做"还原"、不改守卫。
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
        // **预生成入库的画笔库预览图**（构建期生成、随包发布）—— 面板直接用图片，不再逐支实时渲染。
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
    // 浏览器默认来取 favicon：SVG 走 icon-light（512 viewBox，缩到 16px 依然清晰），
    // PNG/ICO 走 assets/brand/png 里预先渲染好的尺寸。
    // **离线优先 PWA 的两条路由**（目标 (A)① 第一步）：
    if path == "/service-worker.js" {
        return match method {
            "GET" => {
                // **注入构建标识** ✓（`build.rs` 已把 commit 编进来 ✓ ⇒ 新构建 ⇒ 新缓存名 ✓）。
                let build_id = format!("{BUILD_ID}{}", cache_bust_suffix());
                let body = SERVICE_WORKER_JS.replace("__BUILD_ID__", &build_id);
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
    //   C/S 前端在"关闭服务器渲染"时复用它们（`callTool` 走本地 WASM）。
    //   与 `viewer-app.js` 同样内嵌，保證单二进制部署。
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
            // **两级帮助**：同一路径、按方法分流 —— POST 是工具调用（`?doc=` 定文档），
            // GET 是工具详情（完整契约，与 `yanshi_help` 的 `names` 模式同一形状；
            // 不需要 doc/token，与 `GET /api/tools` 清单同口径）。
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

/// `GET /health`。
///
/// **详细信息只给本机或持密钥的调用方** ✓（审计 L-2）：
/// 版本／commit／构建时间／工具清单／GPU 探测／缓存计数都是**侦察信息** ✗ ——
/// commit 能对上公开的已知漏洞 ✓，工具清单能省掉攻击者的枚举 ✓。
/// 判据与本机使用者不受影响 ✓（绑回环 ⇒ 一律完整 ✓）；
/// 对外部署要监控 ⇒ 带 `X-Yanshi-Key: <密钥>` 头 ✓（`?key=` 兼容但会把密钥写进访问日志 ✗）。
///
/// **对外未认证时仍返回 `wasm`** ✓：查看器的 `initWasm()` 用它决定要不要加载内核 ✓，
/// 拿掉它会把"对外部署"的每一次打开文档都变成「服务端未启用」✗（那是功能回退，不是加固 ✓）。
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
        .lock()
        .map(|workspace| workspace.len())
        .unwrap_or(0);
    Response::json(
        200,
        &json!({
            "ok": true,
            // **"跑的是哪一版"** ✓：版本 + commit + 构建时间 ✓ —— 排查时最先需要的那一行 ✓。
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
            // **分配探针**（DEF-03 的前置条件）：只在 `YANSHI_ALLOC_PROBE` 开着时才有数字，
            // 关着时全是 0（生产零开销）。用来回答"这一帧的字节是**谁**分配的、新分配还是复用"。
            // **按文件聚合的调用点**（`#[track_caller]`）：回答"这 256 MB 是哪几个文件分配的"。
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
            // ⚠️ 教训 ✓：**`json!` 里不能写语句块** ✗（`unexpected end of macro invocation` ✓）⇒ **∴ 照 `cache_stats` 写成函数调用** ✓。
            "bitmap_cache": bitmap_cache_stats(state),
            "region_cache": region_cache_stats(state),
            "below_reuse": below_reuse_count(state),
            // 判据分不清「真的没命中」与「没走 below 路径」。
            "below_missing": below_missing_count(state),
            "below_wanted": below_wanted_count(state),
            "below_groups": below_groups_count(state),
            "below_groups_peak": below_groups_peak_count(state),
            // **∴ 将来加 GPU 后端时 ✓**：**把这两行改成**从实际后端读**✗**（**如 `renderer.backend()` ✓**），
            //     ⇒ **∴ 于是**：`render_backend` **报了 `gpu`** ✓
            //     ⇒ **∴ 已**改回**：**`render_backend` **只报**真实后端** ✓ ★**** ✓✓
            //
            //   **∴ `render_backend` ✗**：**渲染**真的用了什么**✗
            //     ⇒ **∴ 与 `render_backend` **分开报** ✓**** ✓✓
            //   **∴ 它**读的是 `yanshi-render` 的**进程级记录点**✗
            //       ⇒ **★ 所以**：**`render_backend` **不可能**假装** ✓ ★**** ✓✓
            "render_backend": yanshi_render::last_backend().as_str(),
            "gpu_probe": {
                "available": gpu_probe().0,
                "reason": gpu_probe().1,
            },
            "gpu_adapter_note": gpu_probe().1,
            "max_channel_delta": render_delta_json(),
            //   **∴ 为什么放这里 ✗**：**判据与测量工具**只用 REST** ✓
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
            // **∴ `gpu_mode` ＝ 请求的模式 ✗；`render_backend` ＝ 实际后端 ✓**（分开报 ✓）。
            "gpu_mode": GPU_MODE.get().cloned().unwrap_or_else(|| "auto".to_owned()),
            "blob_fsync": if state
                .workspace
                .lock()
                .map(|workspace| workspace.store().unsupported_sync())
                .unwrap_or(false)
            {
                "unsupported"
            } else {
                "ok"
            },
            "rss_bytes": rss_bytes(),
        }),
    )
}

/// 渲染缓存与像素缓冲的可观测性（设计 1319 行：可观测性含缓存/生命周期指标）。
/// **位图缓存的命中／未命中** ✓（第 93 轮 ✓）—— **纯观测** ✓，不参与任何渲染决策 ✓。
///
/// **为什么单列一段** ✗：它与 `cache`（tile 缓存 ✓）**是两套东西** ✓ ——
/// 前者缓存"**渲染出的 tile**" ✓，后者缓存"**解码后的位图**" ✓ ⇒ **∴ 混在一起就看不出是谁的问题** ✓。
/// **below 复用次数** ✓（第 95 轮 ✓，纯观测 ✓）—— 目标第 4 条的判据用它问
/// "**只改当前层时，下方合成有没有被复用**" ✓（现在还没有缓存 ⇒ **恒 0** ✓）。
fn below_groups_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
        return json!(0);
    };
    json!(workspace.below_groups_count())
}

fn below_groups_peak_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
        return json!(0);
    };
    json!(workspace.below_groups_peak())
}

fn below_reuse_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_reuse_count())
}

/// **★ 区域字节缓存的计数（**纯观测 ✓）✗ ★**（**第 247 轮 ✓）—— **照 `bitmap_cache_stats` 的写法** ✓
///
/// **∴ 为什么要有它 ✗**：**判据 `tool-region-cache-reuse.mjs` 第 2 段要判
/// "**同一子区域第二次渲染**有没有复用**"**✗
///   ＋ **∴ 原来它拿**绝对耗时比**✗ ⇒ **∴ 而**绝对值随机器与构建档位变化**✗
///     （**∴ 实测三档：本机 debug 93 ms ⇒ 红 ✗ CI 31 ms ⇒ 红 ✗ L4 release 10 ms ⇒ 绿 ✓）★★
///     ＋ **∴ 而**那几十毫秒的**大头是**哈希 1 MB 裸像素**✗ 与复用**无关** ✓
///       ⇒ **∴ 于是**：**给它一个**语义读数**✗ **∴ 与机器快慢**无关** ✓ ★★
fn region_cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (hits, misses, stale, evicted) = workspace.region_cache_hits_misses();
    json!({"hits": hits, "misses": misses, "stale": stale, "evicted": evicted})
}

/// **below 缓存累计缺了几格**（第 342 轮，纯观测）—— 照 `below_reuse_count` 的写法。
fn below_missing_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_missing_count())
}

/// **below 缓存累计想要几格**（第 342 轮，纯观测）—— 照 `below_reuse_count` 的写法。
fn below_wanted_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_wanted_count())
}

/// **★ GPU 探测：**真的去看**，而不是写死** ✗ ★**（第 258 轮 ✓；**目标第 7 条 ✓**）。
///
/// **∴ 为什么 ✗**：**实测**（**第 256／257 轮 ✓）**✗**：
///   **∴ 本机有**渲染设备**✗**：`/dev/dri/card1` ＋ **`/dev/dri/renderD128`** ✓
///   **∴ 而**服务端**写死** `gpu_unavailable_reason = "host_has_no_gpu"`** ✓
///     ⇒ **∴ 于是**：**判据** `tool-gpu-probe-honesty.mjs` **当场抓住它**（**退出码 1 ✓）** ✓✓
///   **⇒ ★ 所以**：**硬编码的"没有"**与**硬编码的"有"**一样是**撒谎** ✓ ★**** ✓✓
///
/// **∴ 两面（**AGENTS.md 第 5 条 ✓）★**：
///   **∴ 收益 ✗**：**不引入任何新依赖**✗（**∴ 因此**体积 6.6 MiB、89 包、构建时间**都不变** ✓）
///     ⇒ **∴ 且**：**报出的原因**第一次**来自环境** ✓**** ✓✓
///   **∴ 代价 ✗**：**设备节点**不等于**可用驱动**✗
///     ⇒ **∴ 所以**：**本探测**只能说**"看起来有"**✗ ⇒ **∴ 不能**承诺**能用** ✓
///       ⇒ **∴ 因此**：**真正接入 GPU 计算时**必须**再用 `wgpu` 的 `request_adapter()` 复核** ✓
///         （**∴ 那**是**候选 ②**✗，**见第 256 轮评估 ✓）** ✓✓
/// **★ 适配器级探测（**`--features gpu` 时可用 ✓）✗ ★**（第 266 轮 ✓；**目标第 7 条 ✓）。
///
/// **∴ 两面（**AGENTS.md 第 5 条 ✓）★**：
///   **∴ 收益 ✗**：**结论**来自**真实枚举**✗ ⇒ **∴ 不再**靠设备节点推断** ✓
///   **∴ 代价 ✗**：**要起 `wgpu::Instance`**（**∴ 首次**可能几百 ms ✓）
///     ＋ **∴ 它**只在 `--features gpu` 下编译** ⇒ **∴ 默认构建**不受影响** ✓（**45 包／6.62 MiB ✓）** ✓✓
/// **∴ 不新增依赖 ✗**：**future**用**手写 `block_on`** ✓（**∴ `pollster`**不值一个包** ✓）** ✓✓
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

/// **★ 自检的通道差（**`--features gpu` 时才有实数 ✓）✗ ★**（第 292 轮 ✓；**§6.3 ④ ✓）。
///
/// **∴ 为什么返回 `Value` 而不是数字 ✗**：**没有 feature ⇒ **没有比过**✗
///   ⇒ **∴ 那时**必须报 `null`**✗ ⇒ **∴ 不许**用 `0` 冒充** ✓（**∴ 用 0**会读成「**比过且一致**」✓）** ✓✓
/// **∴ 渲染路的比对差值 ✗**（**`None` ⇒ `null`** ✓；**第 451 轮 ✓）
///
/// **∴ 为什么单列 ✗**：**它**与**自检的差值**是**两条路**✗
///   ⇒ **∴ 混用**会让「**没比过**」看起来像「**比过且一致**」** ✓
///     ⇒ **∴ 而**那**正是**目标第 4 条**禁止的** ✓ **** ✓✓
/// **∴ 已验证 blob 的**缓存条目数**✗**（**第 513 轮 ✓；目标第 6 条 ✓）
///
/// **∴ 为什么暴露它 ✗**：**那个集合原来**只增不减**✗
///   ⇒ **∴ 现在**有上限（**默认 4096 ✓ ／ `YANSHI_VERIFIED_BLOBS_MAX` 可覆盖 ✓）
///     ＋ **∴ 于是**：**它在 `/health` 里**可见** ⇒ **∴ 无界增长**不会再**悄悄发生** ✓ ★**
fn stage_timing_len() -> usize {
    yanshi_render::verified_blobs_len()
}

fn render_delta_json() -> serde_json::Value {
    match yanshi_render::render_delta() {
        Some(v) => serde_json::json!(v),
        None => serde_json::Value::Null,
    }
}

/// **★ 主机侧分段计时 ⇒ JSON ✗ ★**（**第 498 轮 ✓）
///
/// **∴ 五段合一 ✗**：**上行／提交／读回／核对 ＋ 次数** ✓
///   ⇒ **∴ `calls` ＝ 0 ⇒ **其余四个都不可读**** ✓ ★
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

/// **∴ 与差值配套的说明 ✗**（**∴ 让读数**自解释** ✓）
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
    // **∴ ② 找渲染节点 ✗**：`/dev/dri/renderD*` ✓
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
    let Ok(workspace) = state.workspace.lock() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (hits, misses) = workspace.bitmap_cache_hits_misses();
    let missed_bytes = workspace.bitmap_cache_missed_bytes();
    json!({"hits": hits, "misses": misses, "missed_bytes": missed_bytes})
}

fn cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.lock() else {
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

/// 进程常驻内存（Linux：/proc/self/statm 的第二个字段 × 页大小）。
///
/// 只做观测，不参与调度；非 Linux 环境返回 `null`（不假装有数据）。
fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // 页大小取 sysconf 的常见默认值 4096；仅用于量级观测。
    Some(pages.saturating_mul(4096))
}

fn list_documents(state: &ServerState, request: &Request) -> Response {
    if let Some(response) = require_write_access(state, request) {
        return response;
    }
    let Ok(workspace) = state.workspace.lock() else {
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
        let Ok(mut workspace) = state.workspace.lock() else {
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
    // 12.7：打开文档返回内嵌 token 的 URL。
    //
    //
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
    let Ok(mut workspace) = state.workspace.lock() else {
        return internal("工作区锁中毒");
    };
    //
    // 需求 P1 #14 要"画布初始化铺 #faf7f0 暖米色"。`new_document` **工具**早就支持
    // `background`（spec 在 tools.rs:2707、落到 CreateDocument 原子在 document.rs:445），
    // 但**这个端点从来没读它** => 用 HTTP 建"暖米色底"的文档，回读 `get_document` 发现
    // 存的仍是纯白 => 判据 `tool-paper.mjs` 红，我一度以为"文档底色没生效"。
    // **同一件事两条路，必须行为一致**（本仓反复踩过的坑）=> 在这里转发。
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

/// **这个 `Origin` 指的是本地名吗** ✓（第 1440 轮 · DNS rebinding 判定用 ✓）。
///
/// **只看字面 host 本身** ✓ —— 不许做"与 Host 一致就算同源"的相对判断 ✗：
/// rebinding 时 Origin 与 Host **一起**是外域名 ✓ ⇒ 相对判定（`origin_is_acceptable`
/// 的第 ② 条）恰好放行那个要防的形状 ✗。本地名口径：`localhost` ✓／回环 IP ✓
///（`127.x` 与 `::1` ⇒ `IpAddr::is_loopback` ✓，不自己数点分十进制 ✗）。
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

/// **写权限的入口守卫** ✓（第三方代码审计 P0 第 2 条 ＋ 第 1440 轮 DNS rebinding 补口 ✓）。
///
/// `/api/documents` 原先任何人无需凭据即可拿到 **Editor** 令牌 ✓，
/// 与"任意路径写"合起来就是"未授权 + 任意写"完整链 ✗。策略（最小且可预期 ✓）：
/// **绑回环** ⇒ 放行 ✓（本机开发/探针都靠它 ✓）；**绑对外** ⇒ 必须带密钥 `YANSHI_API_KEY` ✓；
/// 没配密钥就**明确拒绝**并给出两条出路 ✓。
///
/// **回环豁免的是"本机的客户端" ✗ 不是"任何碰巧打到回环的请求**" ✓（第 1440 轮 ✓）：
/// DNS rebinding 把域名解析到 `127.0.0.1` ⇒ 浏览器请求**也**落在回环上 ✓、
/// Host 与 Origin 还**彼此一致** ⇒ 相对判定（`origin_is_acceptable` 的第 ② 条）对它无效 ✗。
/// 因此**带 `Origin` 头且来源不是本地名**的请求 ⇒ 即使绑回环也要走密钥通道 ✓。
/// 非浏览器客户端（curl ✓／判据 ✓）**不带 `Origin`** ⇒ 行为不变 ✓；
/// 经反代/隧道对外服务的合法浏览器（Origin 是外域名）与"绑对外"同一口径：**设 `YANSHI_API_KEY`** ✓。
///
/// **为什么抽成函数** ✓：工程包导入与文档删除都会**新建/销毁落盘文档** ✓，
/// 与"开一个文档"是同一级写操作 ✓ ⇒ **必须用同一条策略** ✓。
/// 各写一份必然漂移 ✗（本项目在这上面栽过不止一次 ✓）。
/// **恒定时间比较密钥** ✓（第三方代码审计附带项：`provided == expected` 在**第一个不相等
/// 字节**就短路 ✗ ⇒ 理论上可经**重复计时**逐字节恢复前缀 ✓）。长度仍会泄露 ✗ 但长度不是秘密内容 ✓。
/// 逐字节**按位或累积不等位**、不提前退出 ⇒ 无论哪一位开始不同，耗时只随长度线性变化 ✓。
fn secrets_equal(provided: &str, expected: &str) -> bool {
    provided.len() == expected.len()
        && provided
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |acc, (a, b)| acc | u8::from(a != b))
            == 0
}

/// 服务端配置的 API key（空串按"没配"处理 ✓）。
fn expected_api_key() -> Option<String> {
    std::env::var("YANSHI_API_KEY")
        .ok()
        .filter(|value| !value.is_empty())
}

/// 请求里带的 API key 的**唯一两种形态** ✓：`X-Yanshi-Key` 头（**推荐** ✓）或 `?key=`（兼容 ✓）。
/// **抽成一份** ✓：写权限与 `/health` 的细节开关读的是**同一份** ✓（各写一份必然漂移 ✗）。
///
/// **05 复审 NEW-H2**：查询串里的密钥会进**反向代理与服务端访问日志**、浏览器历史、
/// 以及页面外链的 `Referer` ⇒ 诊断包的脱敏管不到这些通道。通道保留（curl／判据在用 ✓），
/// 但每次命中打一行提醒（**只说事实，不回显密钥** ✓），文案一律改推头。
/// **两个都带时头优先** ✓（头是推荐渠道 ⇒ 更可信的那个说话算数）。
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

/// `/health` 的细节是否可见 ✓（审计 L-2）：绑回环 ⇒ 可见 ✓；
/// 绑对外 ⇒ 只有**配了密钥且请求带对**才可见 ✓；密钥没配／带错 ⇒ 只见存活状态 ✓。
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

/// 导入用的临时目录（`<root>/.imports`）。
///
/// **为什么落在工作区而不是系统临时目录** ✓：同一次导入最终要把整个包读进内存并交给
/// 落盘工作区 ✓ ⇒ 放在**同一个文件系统**上更可控 ✓，也不会在小分区上撑爆 `/tmp` ✗。
fn import_dir(root: &std::path::Path) -> PathBuf {
    root.join(".imports")
}

/// 分片上传 id 的合法形状 ✓（它会被拼进文件名 ✓ ⇒ 必须挡住路径穿越 ✗）。
fn is_safe_upload_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 缺省的**单会话累计**上限（2 GiB ✓ —— 夹具包约 349 MB ⇒ 默认值不许卡住正常导入 ✗）。
const DEFAULT_MAX_IMPORT_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const _: () = assert!(DEFAULT_MAX_IMPORT_TOTAL_BYTES > 349 * 1024 * 1024);

/// 单个上传会话的累计字节上限：环境变量 `YANSHI_MAX_IMPORT_TOTAL_BYTES` 覆盖，
/// 解析不出按缺省（与 `file_source::max_upload_bytes` 的口径逐字一致 ✓）。
///
/// **为什么这是另一个数、而不是复用 `max_upload_bytes`** ✓：后者限的是**单个素材源**
///（一张 PNG、一份 LUT），这里限的是**整个工程包的累计** ⇒ 量级不同（素材 256 MiB ✗
/// vs 工程包几百 MB ✓）。**不设限的后果**：单片有 `MAX_BODY_BYTES` 32 MiB 封顶 ✓，
/// 但分片可以一直追加 ⇒ 24 小时清理窗内，一个放弃或恶意的会话能**把磁盘写满** ✗。
fn max_import_total_bytes() -> u64 {
    std::env::var("YANSHI_MAX_IMPORT_TOTAL_BYTES")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MAX_IMPORT_TOTAL_BYTES)
}

/// **`POST /api/documents/import`：把 `.yanshi` 工程包导入成一份新文档** ✓。
///
/// **为什么要有这条路由** ✗：工具层早就有 `import_project` ✓，查看器也早有一个按钮 ✓，
/// 但那条路收的是**服务器上的路径** ✗ —— 浏览器里的用户拿不到自己的文件 ✓
/// ⇒ "导入"在 Web 上**形同虚设** ✓（这正是产品负责人报的缺口 ✓）。
/// 这里补的是**传输**：把**字节**从浏览器送进服务端 ✓，解析与落盘仍然只有一份实现 ✓
///（`Workspace::import_project` ✓ —— 与 MCP 的 `import_project` 工具**同一条** ✓）。
///
/// **为什么是分片协议而不是一次 POST** ✗：HTTP 请求体上限是 **32 MiB** ✓
///（`http::MAX_BODY_BYTES` ✓，且本服务**不支持 chunked** ✓），
/// 而真实工程包是**几百 MB** ✓（产品负责人给的夹具：492 atom / 约 349 MB blob ✓）
/// ⇒ 一次 POST 根本传不进来 ✓。协议三步（全部落在这一条路由上 ✓）：
///
/// 1. `?begin=1` ⇒ 建一个上传会话，回 `upload_id`、单片上限**与累计上限** ✓；
/// 2. `?upload=<id>&offset=<n>` ⇒ 把这一段追加进临时文件，回**服务端实际收到的字节数**；
///    `offset` 与服务端已经收到的字节数不符 ⇒ **409 并告诉客户端该从哪续** ✓
///    （"静默丢弃一段"会让导入出来的文档**悄悄缺内容** ✗ —— 那是最坏的一种成功 ✓）；
///    累计超过 `YANSHI_MAX_IMPORT_TOTAL_BYTES` ⇒ **拒绝且一个字节都不写** ✓（不封顶 ⇒ 一个
///    放弃的会话能在 24 小时清理窗内**把磁盘写满** ✗）；
/// 3. `?upload=<id>&finish=1[&doc_id=<新 id>]` ⇒ 走真实导入，回**新文档的令牌** ✓。
///
/// **令牌随导入一起回** ✓：令牌是**按文档签发**的 ✗ ⇒ 导入完不给令牌，用户面对的就是
/// "导入成功了但打不开" ✓（旧按钮正是这样，只好让人去敲 curl ✓）⇒ 这里一次给全 ✓。
///
/// **已知的代价**（如实记下 ✗）：`Workspace::import_project` 收 `&[u8]` ✓
/// ⇒ 收尾那一步仍然要把整包读进内存（外加 tar 解析的副本 ✓）
/// ⇒ 分片只解决了"传得进来" ✓，没解决"解析时的内存峰值" ✗（值得单独立项 ✓）。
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

/// 第 ① 步：开一个上传会话（`?begin=1`）。
///
/// 顺手清掉**过期的**半截上传 ✓（24 小时前开始的 ✓）：放弃的会话不该在磁盘上留一辈子 ✗。
/// 只清过期的 ✓ —— 正在传的那个**绝不碰** ✗（时间窗就是这条不变量 ✓）。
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

/// 第 ② 步：追加一片（`?upload=<id>&offset=<n>`）。
///
/// **同一个会话假定单写者** ✓（查看器就是串行上传 ✓）。真并发同偏移的两片会被偏移检查挡住 ✓
/// —— 也就是**响亮地失败** ✓，而不是两段交错拼出一个坏包 ✗。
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

/// 第 ③ 步：收尾（`?upload=<id>&finish=1`）—— 走真实导入并**把令牌一起给** ✓。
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
    let Ok(mut workspace) = state.workspace.lock() else {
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
        .lock()
        .map_err(|_| internal("工作区锁中毒"))?;
    workspace
        .authorize(doc_id, token.as_ref(), TransportKind::Http, "local:http")
        .map_err(|error| Response::from_error(&error))
}

/// 用**显式令牌**授权某个文档（用于「另存为副本」：目标文档的令牌管不到源文档 ✓）。
/// **返回 Principal** ✓（第三方代码审计 P0-1：副本分支要按**源令牌的角色**判"只读不许升级为可写"✗⇒✓）。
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
        .lock()
        .map_err(|_| internal("工作区锁中毒"))?;
    workspace
        .authorize(doc_id, token.as_ref(), TransportKind::Http, "local:http")
        .map_err(|error| Response::from_error(&error))
}

fn document_summary(state: &ServerState, request: &Request, doc_id: &str) -> Response {
    if let Err(response) = authorize(state, request, doc_id) {
        return response;
    }
    let Ok(workspace) = state.workspace.lock() else {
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

/// **`GET /api/diagnostics`：把诊断包（zip）直接交给浏览器** ✓。
///
/// **为什么是独立的一条路由、而不是让查看器去调工具** ✓：工具把 zip 放进 JSON（base64 ✓），
/// 而浏览器要的是**一个可下载的压缩包** ✓ —— 走这条路由就带上
/// `Content-Type: application/zip` 与 `Content-Disposition: attachment` ✓，点一下即下载 ✓。
/// **采集实现只有一份** ✓：与 MCP 的 `collect_diagnostics` 工具**同一个**
/// [`yanshi_server::diagnostics::collect`] ✓ ⇒ 包内条目不会漂移 ✓
///（`scripts/tool-collect-diagnostics.mjs` 断言两面的条目名逐字相同 ✓）。
///
/// **谁能取** ✓：能通过该文档鉴权的**任何角色** ✓ —— 包括 `viewer` ✓。
/// "出事了却只有 owner 能取证"等于没有取证能力 ✓。
///
/// **它不改文档** ✓：采集只读 ✓（`GET` 也表达了这一点 ✓）。
fn diagnostics_route(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let Ok(mut workspace) = state.workspace.lock() else {
        return internal("工作区锁中毒");
    };
    // **与工具面同一条规矩：文档没打开就按需创建** ✓ ——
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

/// 采集诊断时要抹掉的机密值（当前令牌 / API key / 环境里的模型密钥 ✓）。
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

/// **Web 面的诊断事实** ✓ —— 独立路由与 `/api/tools/collect_diagnostics` **共用这一份** ✓。
///
/// **为什么要抽出来** ✗：同一条事实若在两条路上各写一遍 ✓，两边必然慢慢分叉 ✓
///（本项目的老毛病 ✓）⇒ 一处定义、两处使用 ✓。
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

/// **`POST /api/documents/<id>/close`：把文档从内存里放下** ✓（磁盘上的内容**一点不动** ✓）。
///
/// **关闭 ≠ 删除** ✓，所以现在**各有各的路** ✓：
/// 关闭 ⇒ 这里 ✓（`closed` ✓，磁盘上还在 ✓，下次打开就回来 ✓）；
/// 删除 ⇒ `DELETE /api/documents/<id>?confirm=<id>` ✓（不可逆 ✓）。
/// 以前 `DELETE` 走的**就是关闭** ✗ —— 子 agent 把这当成 bug 报上来 ✓
///（"DELETE 返回 closed:true，但文档还在列表里" ✓）：那不是它的错 ✓，
/// 是**方法名与语义对不上** ✓ ⇒ 本次把两者分开 ✓，并让关闭这条**只**回答关闭这件事 ✓。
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
    let Ok(mut workspace) = state.workspace.lock() else {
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

/// **`DELETE /api/documents/<id>?confirm=<id>`：真正把文档从磁盘上删掉** ✓。
///
/// **为什么带 `confirm`** ✓：删除**不可逆** ✗ ⇒ 要求调用方把文档 id **再写一遍** ✓
/// （"手滑点到删除"与"确定要删这一份"必须能区分开 ✓）。缺了或对不上 ⇒ 400 并说清 ✓。
///
/// **为什么走写权限策略而不是文档令牌** ✓：查看器要能删**别的**作品 ✓，
/// 而令牌是**按文档签发**的 ✗ ⇒ 它手里根本没有那些文档的令牌 ✓。
/// 于是用与"新建文档"**同一条**策略 ✓（`require_write_access` ✓：绑回环放行 ✓，
/// 绑对外必须带 `YANSHI_API_KEY` ✓）—— 删一份落盘文档与新建一份落盘文档是同一级动作 ✓。
///
/// **实现只有一份** ✓：这里只做**传输与守卫** ✓，真正动手的是 `Workspace::delete_document` ✓
/// —— MCP 的 `delete_document` 工具调的是**同一个函数** ✓ ⇒ 两个面不可能漂移 ✓。
fn delete_document(state: &ServerState, request: &Request, doc_id: &str) -> Response {
    if let Some(response) = require_write_access(state, request) {
        return response;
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
    let Ok(mut workspace) = state.workspace.lock() else {
        return internal("工作区锁中毒");
    };
    match workspace.delete_document(doc_id) {
        Ok(value) => Response::json(200, &value),
        Err(error) => Response::from_error(&error),
    }
}

/// 上传 blob（`POST /api/blob?doc=..&token=..`，请求体即字节）。
///
/// 返回 `{ok, blob_hash, size, mime_type}`，供 `import_image` 等工具引用。
/// 大小上限与设计的画布规模相称（默认 256MiB，可用 `YANSHI_MAX_UPLOAD_BYTES` 覆盖）。
/// RAW 上传识别探针（设计 5.3）：feature `raw` 开时经 render 挂接点识别
/// RAW 字节并组装 `decoded_from` 概要；关时恒 `None`（调用方走既有分派，
/// 行为与基线逐字一致）。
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

/// RAW 上传识别探针（feature 关）：恒不识别——关构建不许存下读不出的 rawsrc。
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
    // **上限的唯一出处在 `yanshi_server::file_source`**（设计文档第 4 章：同源常量，
    // 工具层的 URL 拉取／base64 通道与本端点共用它，不在两处各写一份）。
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
    //
    // 为什么放在**上传端点**而不是工具里 ✓：工具接收的是 **blob 描述符** ✓（`{blob_hash, size,
    //（工具 ✓、介质路径 ✓、缩略图 ✓ 全都照旧吃 raw ✓）。
    //
    // 详见 `crates/yanshi-render/src/jpeg.rs` 头注与补丁 README「新增外部依赖」一节 ✓）。
    let mut mime_type = declared_mime.clone();
    let mut body = request.body.clone();
    let mut decoded_from = Value::Null;
    // Reference overlays need a browser-decodable source, not a raw paint patch.
    // This opt-in does not alter normal image imports or authorization/size limits.
    let encoded_original = request.header("x-yanshi-preserve-encoded") == Some("1");
    // **相机 RAW 在上传端只识别、不展开**（设计 5.3，RAW 第二包）：识别走
    // 字节探针（经 render 挂接点），**先于声明 mime 的分派**——RAW 文件常被
    // 声明成 image/x-dcraw／octet-stream 甚至误报 image/tiff，字节说了算。
    // `{"format":"raw", ...}` 概要；展开留给取图侧凭对象 raw_develop 记录。
    // feature 关时探针恒 None，本端点行为与基线逐字一致。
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
    let Ok(workspace) = state.workspace.lock() else {
        return internal("工作区锁中毒");
    };
    match workspace.store().put(&body) {
        Ok(hash) => {
            if encoded_original {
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

// Bind a reference grant to the document generation, not merely a reusable id.
fn reference_document_generation(workspace: &Workspace, doc_id: &str) -> Option<String> {
    workspace
        .document(doc_id)?
        .log()
        .atoms()
        .first()
        .map(|atom| atom.id.to_string())
}

// Server-private metadata: generic workspace preferences cannot grant blob access.
// The caller holds the workspace mutex, so upload updates are serialized.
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
    let Ok(workspace) = state.workspace.lock() else {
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
    match store.get(&hash) {
        // `put_blob` 工具**原样存字节** ✓ ⇒ 以前一律标 `image/png` ✗
        Ok(bytes) => Response::bytes(200, sniff_blob_mime(&bytes), bytes)
            .with_header("Cache-Control", "public, max-age=31536000, immutable"),
        Err(error) => Response::from_error(&error),
    }
}

/// 按**前几个字节**判 blob 的真实类型 ✓；认不出来就如实说 `application/octet-stream` ✓，
/// **绝不再谎报 image/png** ✗（谎报会让浏览器解码失败且不报错 ✓——静默吞掉那一类 ✗）。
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
    // `POST /api/tools` 用请求体指定工具名（等价于 /api/tools/{name}）。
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
    let arguments = body
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| body.clone());
    tool_call_with(state, request, &name, arguments)
}

/// **工具详情（两级帮助的第二级，HTTP 面）**：`GET /api/tools/{name}`。
///
/// 返回该工具的**完整契约**（完整 summary + 完整 inputSchema + 示例），与 MCP
/// `yanshi_help` 的 `names` 模式同一形状（测试钉死两者逐字一致）。
/// 与 `POST /api/tools/{name}`（工具调用）同一路径、按方法分流，不冲突；
/// 与 `GET /api/tools` 清单同口径：不需要 `doc` 与 token（详情与文档无关）。
/// 未知名字 ⇒ 404 + 最接近的候选（与 `explain_tool` 同一套候选逻辑，不静默 200 空对象）。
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
    // 与 `doc_param` 同一口径（05 复审 NEW-M1）：非法 doc_id 在边界就 400 说清原因，
    // 不许混到持久层被 `doc_dir` 静默改道成误导性的「文档不存在」。
    if let Err(error) = yanshi_server::persist::FileStore::validate_doc_id(&doc_id) {
        return crate::http::bad_request(error.to_string());
    }
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    // **角色检查已经下沉到工具层** ✓（`ToolRegistry::call` ✓）⇒ 这里**不再重复** ✗。
    //
    // 同一个 viewer 令牌、同一个工具 ✓：`HTTP ⇒ permission_denied` ✓ 而 `WebSocket ⇒ ok:true` ✗。
    if arguments.get("doc_id").is_none() {
        arguments["doc_id"] = json!(doc_id);
    }

    //
    if let Some((status, value)) = control_plane(state, principal.role, &doc_id, name, &arguments) {
        return Response::json(status, &value);
    }

    let Ok(mut workspace) = state.workspace.lock() else {
        return internal("工作区锁中毒");
    };
    // 文档尚未打开时按需创建（与 MCP 一致）。
    // **自己建文档的工具不替它预建** ✓（与 MCP 共用同一条规矩 ✓，判据见
    // **★ 只读工具**不许**替调用方建文档** ★**（第 636 轮；外部 `report.md` 的 D10 ✓）
    //   **症状**：`get_document({"doc_id": "test2"})` 对一个**拼错/不存在**的 id
    //   **修法**：非变更型工具遇到未打开的文档 ⇒ **`reference_not_found`** ✓（**不创建** ✓）。
    let pre_create = !state
        .registry
        .get(name)
        .is_some_and(|spec| spec.creates_own_document());
    if pre_create && workspace.document(&doc_id).is_none() {
        //   ⇒ 上一轮我把**所有**只读工具都拦成 `reference_not_found` ⇒ **弄坏了既有契约** ✗：
        //     MCP 的 `end_to_end_draw_render_and_poll` 与判据 `mcp-swatch-inline-images` 都会
        //     **任何别的 id**（拼错的、不存在的）⇒ 只读工具**报错** ✓（这正是外部 D10 ✓）。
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
    // **真实角色必须带进上下文** ✓：工具层的强制检查读的就是它 ✓（见 `ToolRegistry::call` ✓）。
    .with_role(principal.role)
    .with_wait_for_render(true, 500)
    .with_diagnostics_facts(diagnostics_facts);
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
        // 工具级错误：HTTP 状态按 5.7 错误码映射，响应体保持 10.1/5.7 形状。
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

/// **控制面：在取工作区锁之前就能回答的三件事** ✓（外部测试报告 P1）。
///
/// | 工具 | 为什么不能等锁 |
/// |---|---|
/// | 任意**变更**工具（`busy` 拒绝 ✓） | 长操作持锁 ⇒ 先取锁就变成"排队等它跑完" ✗（原现象 ✓） |
/// | `cancel_operation` | 等锁 ⇒ 要等到被取消的那个操作**自己结束**才生效 ✗（等于没有取消 ✓） |
/// | `get_inflight` | 等锁 ⇒ 恰恰在"卡住"时查不到东西 ✗ |
///
/// 三件事都只读/写 `state.inflight` ✓（**自己的锁** ✓，与工作区无关 ✓）。
/// 工具层仍有同样的实现 ✓（MCP／嵌入式走那边 ✓）—— 这里只是为了**不排队** ✓。
///
/// **返回 `(HTTP 状态, JSON 体)`** ✓：HTTP 用它组响应 ✓，WebSocket 直接把 JSON 体塞进 `ack` ✓
/// （两个入口共用这一份判定 ✓ —— 免得又出现"只堵住了一个入口"✗ 的老问题 ✓）。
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
    // 把它加在函数入口时误伤了 `new_document`——新建文档的 `doc_id` 本来就该是**别的**
    // 单一实现仍与工具层共用（`token::ensure_doc_scope` ✓，规矩各写一份必然漂移 ✗）。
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
            // 只读工具不受影响 ✓（读文档本来就要锁 ✓，而且它们本来就快 ✓）。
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

/// 把 `yanshi://blob/<hash>` 改写成可直接 GET 的 URL（带 doc 与 token，12.7）。
/// **★ 从请求里取 origin（真机报告 P1 #1）★**：优先用 `Host` 头 ✓（反代/自定义端口都对 ✓），
/// 退回 bind 地址 ✓。**注意** bind 若是 `0.0.0.0` 这种"监听全部"的写法，拼出来的 URL 客户端用不了 ✗
/// —— 所以**优先 Host 头** ✓（正常请求都有 ✓）。
///
/// **★ 但 Host 不能无条件回显** ✗（审计 L-3）★：`*_absolute` 形如
/// `http://{Host}/api/blob/…&token=…` ✓ ⇒ 伪造的 Host 会把它指向**别人的域名** ✗
/// 并把 token 一起带过去 ✓ ⇒ 所以只有[可信主机](host_is_trusted)才回显 ✓，
/// 其余一律退回 bind（再不行就只给**相对** URL ✓ —— 客户端自己拼本来也能用 ✓）。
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

/// Host 值是否可信、可以回显进响应 URL ✓（审计 L-3）。
///
/// **放行三类** ✓：① 本机名／回环 IP ✓；② 与 `--bind` 的**具体**主机部分一致 ✓；
/// ③ `YANSHI_PUBLIC_ORIGIN` 里声明的公网主机 ✓（反代部署的显式出口 ✓）。
/// `0.0.0.0`／`::` 是「监听全部」**不是主机名** ⇒ 不参与匹配 ✗；
/// 形状不合法（路径／用户信息／端口越界／未加方括号的 IPv6）⇒ 不信 ✗。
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

/// 拆 `host[:port]` 并校验形状 ✓：只允许主机名字符、IPv6 方括号与数字端口。
///
/// **这就是「别把 Host 当任意字符串拼进 URL」那一步** ✓：`@`／`/`／空白／CRLF
/// 在这里就被拒 ⇒ 拼出来的 origin 不可能改变 URL 的**结构** ✗（审计 L-3）。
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

/// 本机名／回环地址 ✓（与 `origin_is_local` 同一口径 ✓）。
fn is_loopback_host(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
        || name
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `--bind` 的主机部分 ✓ —— **端口可以是 0**（临时端口 ✓：测试与 `--bind 127.0.0.1:0` 都用它 ✓）。
///
/// **为什么不复用 `split_host_port`** ✗：那里的「端口 0 不合法」是**Host 头**的规则 ✓
/// （客户端不会请求端口 0 ✓），套到监听地址上会把 `127.0.0.1:0` 当成**对外** ✗
/// —— CI 上 16 个 `transport` 集成测试与 `tool-import-project` 当场红 ✓。
fn bind_host_part(bind: &str) -> &str {
    if let Some(rest) = bind.strip_prefix('[') {
        return rest.split_once(']').map(|(host, _)| host).unwrap_or(bind);
    }
    if bind.matches(':').count() > 1 {
        return bind;
    }
    bind.split_once(':').map(|(host, _)| host).unwrap_or(bind)
}

/// `--bind` 的**具体**主机部分 ✓；`0.0.0.0`／`::`／空 ⇒ `None`（监听全部不算主机名 ✗）。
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

/// `YANSHI_PUBLIC_ORIGIN` 的主机部分 ✓（反代部署：显式声明"这个 Host 是我"✓）。
///
/// **为什么需要它** ✗：反代后 `Host` 是公网域名 ✓ ⇒ 没有白名单就只能退回相对 URL ✓；
/// 这个变量让运营者**显式**把那个域名加进来 ✓，而不是放宽成"什么 Host 都信" ✗。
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
    /// 传了 `origin`（来自请求的 `Host` 头 ✓）就拼成 `http://host/api/blob/…` ✓；
    /// 没传就保持原来的相对路径 ✓（向后兼容 ✓）。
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

/// `GET /api/tools` 的查询参数转 `ToolsListQuery`。
///
/// 参数名与 MCP `tools/list` 的 `params` 字段同名（`q`／`profile`／`limit`／`offset`），
/// 语义也相同；只有 `profile` 多一种写法：HTTP 查询串里用逗号分隔多值
/// （`?profile=Photo,Svg`）。全不传 ⇒ 空查询 ⇒ 输出与今天逐字节相同。
/// 非负整数解析失败或 profile 名未知 ⇒ `Err` 400（调用方错误，不静默忽略）。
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

/// 取 `doc` 参数（缺失或为空都算参数错误）。
///
/// **05 复审 NEW-M1**：旧实现只查非空 ⇒ 非法 id（`../etc`、超 128、以 `-`/`.` 开头）
/// 一路混到持久层，被 `doc_dir` **静默改道**到 `docs/_invalid` ⇒ 调用方拿到误导性的
/// 「文档不存在」而真实原因是「doc_id 不合法」。现在在 HTTP 边界就 400 并给出原因
/// （也省掉一次无谓的 `load_atoms`；路径穿越本来就被白名单兜住，这里修的是**错误语义**）。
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

/// WASM 产物是否可用（`/health` 与查看器据此决定是否启用本地乐观渲染）。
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

/// **错误里只报文件名** ✓（审计 L-2：完整路径会泄露 `--root`／安装目录 ✗）。
/// 调用方本来就知道自己请求的是哪个文件 ✓ ⇒ 报文件名照样能照做 ✓。
fn asset_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "（未知文件）".to_owned())
}

/// 只允许取 `wasm-bindgen --target web` 生成的白名单文件，避免路径穿越。
///
/// **★★★ 必须同时提供 `snippets/` 子路径 ✗ ★★★**（**第 736 轮：**CI 与本地双双复现 ✓）
///   **∴ 症状 ✗**：**内核加载失败 ⇒ `window.yanshiStats.wasm === false`** ✓
///     ＋ **∴ 而**两条浏览器判据因此红**✗（**`browser-cs-render-switch` **EXIT=3** ／
///       **`browser-offline-shell` **EXIT=1** ✓）★
///   **∴ 根因（**实测响应体 ✓）✗**：**旧代码对含 `/` 的名字**一律** `bad_request("非法资源名")`** ✓
///     ＋ **∴ 而** `wasm-bindgen --target web` **生成的 `yanshi_wasm.js`**
///       **里有** `import * as import1 from "./snippets/yanshi-wasm-<hash>/inline0.js"`** ✓
///       ＋ **∴ 于是**浏览器**请求那个 URL**✗ ⇒ **∴ 命中** 400**✗ ⇒ **∴ 整个 ES module 图**加载失败** ✓ ★
///   **∴ 修法 ✗**：**顶层 4 个白名单照旧**✗ ＋ **∴ 额外**允许
///     `snippets/<一段安全字符>/<安全名>.js`** ✓
///     ＋ **∴ 安全边界（**比放行整个目录更窄 ✓）★**：
///       **∴ ① 逐段校验字符集**（`[A-Za-z0-9._-]` ✓）✗ ⇒ **∴ 不可能**有绝对路径／`..`／反斜杠 ✓
///         ＋ **∴ ② 段数**恰好 3**✗ ＋ **∴ 首段必须是** `snippets`** ✓
///           ＋ **∴ ③ 末段必须以** `.js` **结尾** ✓
///             ＋ **∴ ④ 仍然**再查一遍 `..`**✗（**∴ 纵深防御 ✓）★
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

/// `GET /mediums/{file}`：提供 `assets/mediums/` 下的介质插件 ✓。
///
/// 只接受 **直接位于该目录、以 `.wasm` 结尾** 的文件名 ✓（拒绝 `..`、`/` 与其它扩展名 ✓），
/// 因此不会把仓库里任意文件暴露出去 ✓（与 `/brand/` 的白名单同思路 ✓，
/// 但这里允许"加一个插件就多一个文件" ✓ —— 正是设计里"介质可扩展"的诉求 ✓）。
/// `GET /samples/{file}`：**随仓库发布的示例画面** ✓。
///
/// **白名单** ✓（与品牌资源同一考虑 ✓）：只发 `assets/samples` 下、名字在清单里的 PNG ✓，
/// 不做路径拼接 ✗ ⇒ 不可能借它读到仓库里的别的文件 ✓。
const SAMPLE_FILES: [&str; 6] = [
    "sample-oil.png",
    "sample-watercolor.png",
    "sample-brush.png",
    "sample-reference.png",
    "sample-lake.png",
    "sample-yanshi.png",
];


/// `GET /brushes/{file}.myb`：把**笔刷文本**发给浏览器 ✓。
///
/// **只接受直接位于笔刷目录下、以 `.myb` 结尾的名字** ✓（与 `/mediums/` 同一条规矩 ✓：
/// 拒 `..`、`/`、`\\`、其它扩展名 ✓ ⇒ 不可能借它读到仓库里别的文件 ✓）。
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
        let alt = root.join("brushes").join(&encoded);
        if alt.exists() {
            path = alt;
        }
    }

    match std::fs::read(&path) {
        Ok(bytes) => {
            //（门面没有 base 输入 ⇒ 起点不同 ⇒ 预览会漂 ✗）。判定用**工具层那一个函数** ✓。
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

/// **监听地址是不是只在本机** ✓ —— 用来决定"能不能匿名发写权限令牌"（见 `create_document`）。
/// 判据从宽到严 ✓：`127.` / `::1` / `localhost` 都算回环 ✓；`0.0.0.0`、`[::]`、具体外网地址都**不算** ✗。
/// **与 Host 白名单共用同一条回环判定** ✓（`is_loopback_host` ✓，一份实现 ✓）。
/// **端口不参与判定** ✓：`127.0.0.1:0`（临时端口）也是回环 ✓。
fn bind_is_loopback(bind: &str) -> bool {
    is_loopback_host(bind_host_part(bind))
}

/// `GET /brush-previews/{file}`：**预生成入库的画笔预览图 / 索引**。
///
/// 白名单（与 `/mediums/`、`/brushes/` 同一条规矩）：只接受该目录下、以 `.png` 或 `.json` 结尾的文件名，
/// 拒 `..`、`/`、`\\` ⇒ 不可能借它读到仓库里别的文件。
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

/// **`GET /showcase/{file}`：发一张**作品展示图** ✓**（2026-10-16 ✓）。
///
/// **查找顺序与 `/textures/` 逐字一致** ✓（**工作区缓存优先 ✓、内置其次 ✓**）——
/// **∴ 为什么必须一致 ✗**：两处各写一套 ⇒ 迟早漂移 ✓（那正是"界面显示的 A 与真铺上去的 B 不一样" ✗）。
/// **∴ 只接受直接位于目录下的 `.png`** ✓（挡 `..`／`/`／别的扩展名 ✓ ⇒ 不暴露仓库任意文件 ✓）。
/// **∴ 资产是随版本走的** ✓ ⇒ 长缓存 ✓（与 `/textures/`、`/samples/` 同一取舍 ✓）。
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

/// **`GET /textures/{file}`：发一张纹理（用于界面预览缩略图 ✓）** ✓。
///
/// **查找顺序与工具层一致** ✓（真实用户要求 ✓）：**工作区缓存优先 ✓、内置其次 ✓** ——
/// 与 `list_assets` / `resolve_asset` 的优先级**必须相同** ✗
///（各判一次必然漂移 ✓：界面显示的是 A ✓、真铺上去的是 B ✗ —— 正是"两边不一样"的那类 bug ✓）。
/// `GET /palettes/{file}`：`assets/palettes/` 下的调色板文件（`.json` / `.gpl`）✓。
///
/// **只接受直接位于目录下的这两种扩展名** ✓（挡 `..`、`/`、`\` ⇒ 不暴露仓库任意文件 ✓）。
/// **缓存 1 小时** ✓（`check-cache-headers.mjs` 的口径：调色板是原地重写的，不能 immutable ✓）。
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

/// **`GET /fonts/{file}`：发一支**自托管的预置字体**（字体方案 Phase 2）** ✓。
///
/// **∴ 为什么要这条路由 ✗**：**`@font-face` 里的 `src` 必须能从 HTTP 拿到** ✓
///   （**∴ 浏览器**读不到**服务器上的文件 ✓）⇒ **∴ 与 `/textures/`／`/mediums/` **同一形状** ✓ ★
/// **∴ 只接受直接位于 `assets/fonts` 下的 `.ttf`／`.woff2`** ✓（**挡 `..`、`/`、其它扩展名 ✓）★
/// **∴ 长缓存 ✗**：**字体是**随版本走的资产**（**文件名不带哈希也能长缓存 ✓ —— 换字体就换名 ✓）★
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

/// `GET /assets-index.json`：**前端 `list_assets` / `list_textures` 读的那份索引** ✓。
///
/// **为什么必须在服务端生成** ✗：索引原先**只有** `scripts/pwa-sync-viewer.mjs` 写一份
/// （`web/assets-index.json` ✓）—— 而 `yanshi-serve` 的托管树里**没有 `web/`** ✓
/// ⇒ 两个端点 `fetch("/assets-index.json")` 恒 404 ⇒ 恒回 501 `index_missing` ✓
/// （自 `003f7a1d` 起就如此 ✓）。
///
/// **形状照生成器** ✓（`pwa-sync-viewer.mjs:515-538`）：顶层四个键
/// `palette` / `texture` / `brush` / `medium` ✓，每项 `{name, bytes}` ✓，
/// `bytes` 就是**文件字节数**（生成器用 `statSync(full).size` ✓），只取**直接子文件** ✓。
/// **目录缺失 ⇒ 该键空数组** ✓（不是 500 ✓ —— 与生成器「找不到就 WARN 跳过」同义 ✓）。
///
/// **四类的根与对应静态路由一致** ✓（各写一套必然漂移 ✓）：
/// - `brushes` ⇒ `--assets-dir/brushes`（`brush_text_asset` ✓）
/// - `mediums` ⇒ `--medium-dir`（缺省跟随资产根，`medium_asset` ✓）
/// - `textures` ⇒ `<root>/textures` 优先、`<assets-dir>/textures` 其次（`texture_asset` ✓）
/// - `palettes` ⇒ `--assets-dir/palettes`（本服务端暂无 `/palettes/` 路由，但资产根就是这里 ✓）
///
/// **只读名字与大小** ✓：不把整支笔刷读进内存 ✓。**不缓存** ✓：目录内容会变
/// （用户导入笔刷／纹理 ✓）⇒ 冻结列表会让界面显示旧表 ✗。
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

/// 读一个资产目录里的**直接子文件**：`(name, 字节数)`，按名字升序 ✓。
/// 目录不存在／读不了 ⇒ 空表 ✓（缺失不是错误 ✓）；子目录不计入 ✓。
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

/// `(name, bytes)` ⇒ `[{"name": …, "bytes": …}]`（生成器的每项形状 ✓）。
fn index_json(entries: &[(String, u64)]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|(name, bytes)| json!({ "name": name, "bytes": bytes }))
            .collect(),
    )
}

/// 品牌资源白名单（避免把任意仓库文件暴露出去）。
const BRAND_FILES: [(&str, &str); 14] = [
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
];

/// **Service Worker**（离线优先 PWA 第一步）：缓存外壳，服务端不在时页面仍能打开。
/// 上面那个标识的**可读副本** ✓（`viewer.rs` 注入页面时要用 ✓ —— 两边的缓存名必须**一模一样** ✗，否则查不到 ✓）。
pub const BUILD_ID_TEXT: &str = BUILD_ID;

/// **这份构建的标识** ✓（`build.rs` 编进来的短 commit ✓；取不到就退回版本号 ✓）。
/// 它进 SW 的**缓存名** ✓ ⇒ 新构建自动作废旧外壳 ✓。
const BUILD_ID: &str = match option_env!("YANSHI_COMMIT") {
    Some(commit) => commit,
    None => env!("CARGO_PKG_VERSION"),
};

/// **Service Worker 脚本** ✓（离线优先 PWA 的第一步 ／ (A)① 的**第一个可打包静态产物** ✓）。
///
/// 它从 `viewer.rs` 的字符串里**拆成独立文件** ✓，理由有两条 ✓：
///   ① **SW 必须是独立可寻址资源** ✓ —— 内嵌在页面里的脚本**无法注册为 SW** ✗；
///   ② **离线预缓存需要一份可枚举、可打包的清单** ✓ —— 独立文件才能被 `package-release.sh` 复制、
///      被校验、也被 SW 自己 `cache.add` ✓。
///
/// 内容里的 `__BUILD_ID__` 是**构建标识占位** ✓，由用法处替换 ✓（**两侧必须一致 ✗**）。
const SERVICE_WORKER_JS: &str = include_str!("../assets/service-worker.js");

/// **PWA manifest**（可安装）。
const WEB_MANIFEST_JSON: &str = r##"{ "name": "偃师 Yanshi", "short_name": "偃师", "start_url": "/", "display": "standalone", "background_color": "#ffffff", "theme_color": "#ffffff", "icons": [ { "src": "/brand/svg/icon-light.svg", "sizes": "any", "type": "image/svg+xml" } ] }"##;

/// `GET /brand/{file}` 与 favicon：只提供白名单里的品牌资源。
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

/// `GET /api/atoms?doc=<id>&since=<seq>`：完整原子（含 payload），供客户端本地折叠。
///
/// 客户端折叠必须拿到完整原子（6.8）；`get_log` 工具只返回元数据用于轮询与展示。
fn atom_list(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    if let Err(response) = authorize(state, request, &doc_id) {
        return response;
    }
    //     `?limit=-1` 被当成 10000 ✓ ⇒ 调用方以为自己在"从某处续读"或"只要 N 条" ✓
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
    let Ok(workspace) = state.workspace.lock() else {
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

/// `POST /api/atoms?doc=<id>`：客户端构造的原子（自带 ULID）直接提交。
///
/// 与工具路径的区别：**id 由客户端生成**，重复提交同一 id 幂等命中（12.2），
/// 客户端因此可以安全重试；这是 WASM 侧本地乐观渲染的服务端入口。
fn atom_submit(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    // **`/api/atoms` 是直写端点，绕过了工具面的 mutating 闸** ✓（第三方代码审计 P0-2）：
    // 但本端点直接 `workspace.commit` ✗ ⇒ viewer 令牌照样能经此处改文档 ✗。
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
    let Ok(mut workspace) = state.workspace.lock() else {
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
            // 回带**服务端权威原子**（含 seq）：客户端据此把同一原子应用到本地日志，
            // 不必猜测 seq，也不会因为并发原子错位（WASM 乐观渲染的校正依据）。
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
    Response::from_error(&YanshiError::new(
        ErrorCode::ResourceExhausted,
        ErrorContext::detail(detail),
    ))
}

// ---------------------------------------------------------------------------
// WebSocket
// ---------------------------------------------------------------------------

/// **这个 `Origin` 能不能接受** ✓（用于 WebSocket 升级的跨站防护 ✓，见 `handle_websocket`）。
///
/// 放行条件（任一 ✓）：① `Origin` 的 host 是**本机**（`localhost` / `127.x` / `::1` ✓）；
/// ② 与本请求 `Host` 头的 host **一致**（同源页面 ✓）。其余一律拒 ✗。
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

    // 订阅推送（6.8）：控制流全局、数据流按视口过滤。
    let session = format!("session:ws:{}", yanshi_core::Ulid::new().encode());
    let subscriber = {
        let Ok(mut workspace) = state.workspace.lock() else {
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

    // 推送线程：把广播器里排队的事件写给客户端（含其他客户端触发的变更）。
    let push_state = Arc::clone(&state);
    let push_closed = Arc::clone(&closed);
    let push_writer = Arc::clone(&write_stream);
    let push_doc = doc_id.clone();
    let mut watch_tail = if state.options.watch {
        state.options.root.clone().map(|root| {
            let log = root.join("docs").join(push_doc.clone()).join("atoms.jsonl");
            let head = state
                .workspace
                .lock()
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
    let pusher = thread::spawn(move || {
        while !push_closed.load(Ordering::SeqCst) && !push_state.shutdown.load(Ordering::SeqCst) {
            thread::sleep(interval);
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
                            if let Ok(mut workspace) = push_state.workspace.lock() {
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
                let Ok(mut workspace) = push_state.workspace.lock() else {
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
                //   持锁跨整批会把**读循环的响应**（pong / 工具 ack）一起卡住 ✗；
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

    // 读循环：处理客户端消息（工具调用、订阅、ping）。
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
    if let Ok(mut workspace) = state.workspace.lock() {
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
    // **调用者角色** ✓：工具层的权限检查要用 ✓（此前这条路径没有它 ✗ ⇒ 那就是漏洞所在 ✓）。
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
                .lock()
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
                        let Ok(mut workspace) = state.workspace.lock() else {
                            let _ = send_json(
                                write_stream,
                                &json!({"type": "error", "request_id": request_id,
                                        "error": {"code": "resource_exhausted", "message": "工作区锁中毒"}}),
                            );
                            return;
                        };
                        let mut context =
                            ToolContext::new(&mut workspace, doc_id, actor, "session:ws")
                                // 而"**能不能改文档**"由工具层按 `role.can_edit()` 判 ✓ ⇒ 两者**各司其职** ✓。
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
        // 这条路径没有请求上下文（工具层内部用）=> 保持**相对路径** ✓（传 `None` ✓）。
        let value = rewrite_blob_urls(value, doc_id, None, None);
        // **派生产物登记** ✓（审计 P1 存量 5.5）：WS 工具响应里的导出/预览 URL 同样记产出者 ✓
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
        ("DELETE /api/documents/{id}", "关闭文档（需 token）"),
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
    ])
}

/// 便于工具层：`Role` 是否允许跨 actor revert（12.5）。
pub fn owner_from_role(role: Role) -> bool {
    role.can_revert_others()
}

#[cfg(test)]
mod secrets_tests {
    use super::secrets_equal;

    /// **密钥比较**：长度不等 ⇒ 假 ✓；逐字节相同 ⇒ 真 ✓；**同长度只差一个字节 ⇒ 假** ✓
    /// （这一条就是"短路比较看起来也一样"的差别所在 ✗⇒✓）。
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
    use super::{bind_host, host_is_trusted};

    /// **Host 回显白名单** ✓（审计 L-3）——只认本机／`--bind` 的具体主机／
    /// `YANSHI_PUBLIC_ORIGIN` ✓；形状不合法一律不信 ✗。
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

        // 形状：不许把路径／用户信息／空白拼进 origin。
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
    ///
    /// 页面按缓存名开缓存、SW 按缓存名安装与清理 ✗ ⇒ **名字一分岔 ⇒ 就会读到旧外壳** ✗
    /// （第 210 轮查到的真因：**旧 js 配新 wasm ⇒ 内核预览失败** ✓）。
    ///
    /// **变异判据** ✓：把**任一侧**的 `yanshi-shell-` 名字改掉（或去掉 `__BUILD_ID__` 替换）⇒ 红 ✓。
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
    /// 保留构建标识占位 ✓、且外壳清单里含**共享内核两件** ✓。
    ///
    /// **变异判据** ✓：① 把资产文件删掉 ⇒ 红 ✓；② 去掉 `__BUILD_ID__` 占位 ⇒ 红 ✓；
    /// ③ 从外壳清单里删掉任一内核条目 ⇒ 红 ✓（**内核缺席会导致离线时内核拿不到** ✗ —— 第 213 轮的教训 ✓）。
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

    use super::*;

    fn state() -> ServerState {
        let settings = DocumentSettings::default();
        let workspace = Workspace::in_memory(settings);
        let inflight = Arc::clone(workspace.inflight());
        ServerState {
            workspace: Mutex::new(workspace),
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
            derived_blobs: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// **`GET /assets-index.json`** ✓：四类键、名字、字节数、排序、缺失目录 ⇒ `[]`。
    ///
    /// **这条判据守的缺陷** ✓：路由原本**不存在** ⇒ `list_assets` / `list_textures`
    /// 的 `fetch("/assets-index.json")` 恒 404 ⇒ 恒回 501 `index_missing` ✓。
    /// **变异**：把 `assets_index` 里的 `brushes` 换成不存在的子目录 ⇒ 该键红 ✓；
    /// 把目录缺失改成 404／500 ⇒ 后半段红 ✓。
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
    /// 此前 HEAD 直接返回 405（本仓库自己的诊断脚本就被误导过一次）。
    #[test]
    fn head_matches_get_headers_without_a_body() {
        let state = state();
        let mut get = request("GET", "/");
        get.path = "/".to_owned();
        let get_response = route(&state, &get);
        assert_eq!(get_response.status, 200);

        // 走与连接循环相同的分支：HEAD 按 GET 路由，只写头部。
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
    ///
    /// **判据** ✓：① 这个路由回 200 且不是 `method_not_allowed`（修复前正是它 ✗ —— 只能 POST ✓）；
    /// ② 清单里的工具名**与注册表逐个相同** ✓（两边现在都调 `tools_list_json` ✓ ⇒ "逐字相同"是**结构性**的 ✓，
    /// 这里把它钉住 ✓）；③ 每一条都带 `inputSchema` 与 `description` ✓（否则 agent 还是得读源码 ✗）。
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
        // **profiles 也一起报** ✓（调用方才知道"哪些组开着" ✓ —— 与未知工具那条错误同源 ✓）。
        assert!(
            value["profiles"].is_array(),
            "清单里应当带 profiles：{value}"
        );
    }

    /// **两级帮助：HTTP 详情与 `yanshi_help` 是同一份完整契约** ✓。
    ///
    /// **判据**：① `GET /api/tools/{name}` 回 200，内容 == `tool_full_value(name)`（逐字一致是
    /// 结构性的：详情与 `yanshi_help` 调同一个函数）；② 详情的 description 是完整 summary、
    /// 带 example、带长参数描述 —— 与清单里的精简条目（摘要、无 example）逐项不同；
    /// ③ 未知名字 ⇒ 404 + 最接近的候选（不静默 200 空对象）；④ 详情不需要 doc/token。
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
        // 同一工具在清单里是精简条目：摘要、更短、无 example。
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
        let mut workspace = state.workspace.lock().unwrap();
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
    /// 界面上传走的是浏览器解码 ✓（`importLocalImage` ✓），所以这个缺口此前被遮住了 ✓。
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
    /// `POST /api/blob` 入库 ⇒ mime 改报 rawsrc、`decoded_from.format="raw"`、
    /// 存入字节与源逐字节相同、hash = 内容寻址结果（与服务端 store 直存
    /// 一致 ⇒ 与 put_blob 通道同源，判据 j 的 HTTP 侧）。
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
        let workspace = state.workspace.lock().unwrap();
        let direct = workspace.store().put(&bytes).unwrap().to_string();
        assert_eq!(hash, direct, "HTTP 通道的 hash 必须等于内容寻址结果");
        let parsed: yanshi_core::BlobHash = hash.parse().unwrap();
        let stored = workspace.store().get(&parsed).unwrap();
        assert_eq!(stored, bytes, "存入字节必须与源逐字节相同");
    }

    /// feature 关：同一份 DNG 字节走 HTTP 上传**不被识别**——按声明 mime
    /// 的既有分派走（缺省 octet-stream ⇒ 原样存入、mime 保持声明值、
    /// decoded_from 为 null），与基线逐字一致，不许留下 rawsrc。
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

        // ③ 副本出现在文档列表里，且能用自己的令牌读写。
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

        // 4×4 不透明红色 RGBA8 —— 查看器从本地文件解出的就是这种格式（`image/x-yanshi-raw`）。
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

        // 直接问内核/服务端要该区域像素：必须看到导入的红色。
        let rendered = call_tool(
            &state,
            "doc_import",
            &token,
            "render_region",
            &json!({"region": {"x": 0, "y": 0, "w": 4, "h": 4}, "raw": true}),
        );
        assert_eq!(rendered["ok"], json!(true), "{rendered}");
        // 注意：响应里的地址已被改写成可直接 GET 的 `/api/blob/<hash>?doc=..` 形式，
        // 不再是 `yanshi://blob/<hash>`（我第一次就按后者解析，结果拿到非法 hash）。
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
            .lock()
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
        // 可观测性：缓存与内存字段必须存在（设计 1319 行的可观测性要求）。
        let health = body_json(&health);
        assert!(
            health["cache"]["used_bytes"].is_u64(),
            "缓存字段缺失：{health}"
        );
        assert!(
            health["cache"]["evictions"].is_u64(),
            "淘汰计数缺失：{health}"
        );
        // 未打开任何文档时缓存为空，且像素估算为 0。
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
    /// 版本／commit／构建时间／工具数／缓存计数都是侦察信息 ⇒ 未认证不报 ✓。
    /// **但 `wasm` 必须留** ✓：查看器的 `initWasm()` 靠它决定要不要加载内核 ✓
    /// （拿掉它 = 每一次对外打开文档都变成「服务端未启用」✗）。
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
    /// （这条读的是 `health` 实际调用的同一份判定 ✓。）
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
    ///（头是推荐渠道 ⇒ 更可信的那个说话算数 ✓）；只给查询串仍兼容 ✓（curl／判据在用 ✓）。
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

        // 再次打开同一文档同样返回 token（幂等）。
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

        // 无 token。
        let mut no_token = request("POST", "/api/tools/create_layer?doc=doc_auth");
        no_token.body = br#"{"layer_id":"layer_1"}"#.to_vec();
        let response = route(&state, &no_token);
        assert_eq!(response.status, 403);
        assert_eq!(
            body_json(&response)["error_code"],
            json!("permission_denied")
        );

        // 错误 token。
        let bogus = "0".repeat(64);
        let mut bad = request(
            "POST",
            &format!("/api/tools/create_layer?doc=doc_auth&token={bogus}"),
        );
        bad.body = br#"{"layer_id":"layer_1"}"#.to_vec();
        assert_eq!(route(&state, &bad).status, 403);

        // 正确 token。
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

        // 缺少必填参数 → 400。
        let mut missing = request(
            "POST",
            &format!("/api/tools/delete_object?doc=doc_err&token={token}"),
        );
        missing.body = br#"{}"#.to_vec();
        assert_eq!(route(&state, &missing).status, 400);

        // 未知工具 → 400 invalid_argument。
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
    ///
    /// **守卫来历**：本测试的前身守的是旧口径「缺省 = 已实现全量」——新增工具组
    /// 必须同时纳入服务端默认 profile，否则会出现「工具存在但线上报未知工具」
    /// 的割裂（`add_adjustment`、变更集面板曾如此，即「界面做了、工具没放行」）。
    /// 期 1 F 轮把缺省改成常用集时，本守卫随之改写为「annotation/collab/conflict
    /// 不得混入缺省」：三层退出缺省，其代价（评论/批注/冲突面板在缺省会话下报
    /// 「未知工具」）当时已明示。**期 1 尾单（Wang 2026-10-24）裁定三层加回**——
    /// 查看器面板属必备面——本守卫的实质断言就此恢复为旧口径的「缺省须含
    /// annotation/collab/conflict 组」，防的仍是同一类回归：面板在、工具没放行。
    /// 同时防反向漂移：缺省组成不得被悄悄改离 `Profile::DEFAULT`
    /// （成员表由 yanshi-server 侧防漂移测试逐项钉死）。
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
        // 缺省 = 全量减 Study 专属工具：Study 工具须显式 `--profile study` 点名，
        // 不在缺省内；此前“缺省与全量相等”的旧不变量自 Study 组设立起不再成立。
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
    /// ⇒ 但分片可以**无限续** ⇒ 一个放弃的会话能在 24 小时清理窗内把磁盘写满 ✗。
    /// 拒绝还必须**一个字节都不写** ✓ —— 写完再拒 ⇒ 偏移前移 ⇒ 客户端陷入「续传仍超限」✗。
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
    /// 有效值 ⇒ 生效。（「缺省不许卡住约 349 MB 的夹具包」那条改成**编译期**守卫 ✓
    /// —— 见 `DEFAULT_MAX_IMPORT_TOTAL_BYTES` 下面那句 `const _: () = assert!(…)`。）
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
    /// 一支 A 文档的 viewer/editor 令牌就能**枚举／打断任意文档**的在飞操作 ✗。
    /// HTTP 与 WebSocket 都只经过 `control_plane` 这一份判定 ✓（同一规矩只写一处 ✓）。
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
    /// `control_plane` 对**每个**工具名都会跑一遍，而很多工具的 `doc_id` 入参本来就该
    /// 指向别的文档（`new_document` 要新建 `sem1` ⇒ 拿 `sem0` 的 editor 令牌是合法用法 ✗）。
    /// 上一版把 `ensure_doc_scope` 写在函数入口 ⇒ `tool-session-semantics` 当场红
    /// （`new_document` 变 403）。
    /// 变异：把那两个分支里的门禁挪回 `match name` 之前 ⇒ 本条红 ✓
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
    /// 域名被解析到 `127.0.0.1` ⇒ 请求照样落在回环 ✓、Host 与 Origin 还彼此一致 ✗
    /// ⇒ 相对判定无效 ⇒ 这种请求必须与"绑对外"同一口径：没有 `YANSHI_API_KEY` 就拒 ✓。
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
    /// rebinding 时 Origin 与 Host **一起**是外域名、彼此完全一致 ✓ —— 那正是要拦的形状 ✓。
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
}
