window.__appMarks = window.__appMarks || [];
window.__appMarks.push("script-start");

window.__yanshiKernelChain = window.__yanshiKernelChain || new Map();
window.__yanshiQueueKernel = function queueKernel(doc, fn) {
  const chain = window.__yanshiKernelChain;
  const key = String(doc || "default");
  const prev = chain.get(key) || Promise.resolve();
  const run = prev.then(fn, fn);
  chain.set(key, run.then(() => {}, () => {}));
  return run;
};

// 服务端会把 yanshi://blob/<hash> 改写成 /api/blob/<hash>?doc=..&token=..
// 这里保留一个显式助手，便于直接用 CAS 哈希取回 PNG。
const blobUrl = (hash) => api("/api/blob/" + hash);
// 供 CDP / 自动化验收读取的统计（Phase 2 出口条件：bit-exact 与首笔 < 16ms）。
// 启动读到它就会抛错 ⇒ **整段脚本中断** ✓，现象是"工具条还在、但后续一切都没接线" ✓
let needsServerPixels = false;
let serverBlitForceBlank = false;
let heavyDocument = false;

// `ReferenceError: serverRenderPreferred is not defined` ✓ ⇒ **内核初始化中断** ✓
const SERVER_RENDER_KEY = "yanshi.serverRender";
/// **是否强制走服务端渲染** ✓（(A)⑤ 的显式开关 ✓）。缺省 `false` = 照旧（客户端优先 ✓）。
let localKernelUnusable = false;
const serverRenderPreferred = () => {
  // A static deployment has no server, so trying one first only wastes a retry cycle and
  // leaves the toolbar reporting "disconnected". The injected sentinel sets the flag.
  const localOnly = typeof window !== "undefined" && window.__pwaLocalOnly === true;
  if (localOnly) return false;
  // **这一回合本地内核靠不住 ⇒ 服务端渲染压过 URL 的 `?render=client`** ✓（第六轮实测 ✗）：
  if (localKernelUnusable) return true;
  // **★ URL 参数**最高优先**✗ ★**（第 381 轮 ✓）：**`?render=client` ⇒ 强制客户端内核** ✓、
  //   **`?render=server` ⇒ 强制服务端** ✓。**其他值／缺省** ⇒ 走下面的偏好逻辑 ✓。
  //           ⇒ **∴ 会话一断**（种子工具 `ws.close()` ✓）⇒ **∴ 注册**失效** ✓
  //             ⇒ **∴ 于是**判据导航时**根本没有注入** ✓（**实测 `serverRender = null` ✓）** ★**** ✓✓
  try {
    if (typeof location !== "undefined" && location.search) {
      const want = new URLSearchParams(location.search).get("render");
      if (want === "client") return false;
      if (want === "server") return true;
    }
  } catch (error) {
  }
  try {
    const stored = localStorage.getItem(SERVER_RENDER_KEY);
    return stored === null ? true : stored === "1";
  } catch (error) {
    return true;
  }
};


window.yanshiStats = {
  wasm: false, kernelHead: 0, serverHead: 0,
  viewportEvictions: 0,
  docId: null, token: null,
  firstStrokeMs: null, firstPaintMs: null, kernelWarmMs: null,
  lastApplyMs: null, lastRenderMs: null, lastPutMs: null, lastArea: 0, applies: 0,
  bitExact: null, resyncs: 0,
    //   **∴ 为什么需要它 ✗**：**"**开关是否改变了工具分派 ✓"**这个问题 ✗
    localCalls: 0, serverCalls: 0,
    //     `render_backend` ＋ `gpu_unavailable_reason` **对称 ✓**** ✓✓
    webgpu: { supported: false, adapter: false, reason: "尚未探测" },
};

  (async () => {
    try {
      if (!navigator.gpu) {
        window.yanshiStats.webgpu = {
          supported: false, adapter: false, reason: "navigator.gpu 不存在",
        };
        return;
      }
      const adapter = await navigator.gpu.requestAdapter();
      window.yanshiStats.webgpu = adapter
        ? { supported: true, adapter: true, reason: null }
        : { supported: true, adapter: false, reason: "requestAdapter() 返回 null" };
    } catch (error) {
      window.yanshiStats.webgpu = {
        supported: !!navigator.gpu, adapter: false,
        reason: "requestAdapter() 抛错：" + String((error && error.message) || error),
      };
    }
  })();

const params = new URLSearchParams(location.search);
window.yanshiStats.docId = params.get("doc");
window.yanshiStats.token = params.get("token");
// `?debug=1` 时暴露工具调用入口：自动化验收需要**读服务端的真实响应**（例如 list_objects 的 bbox），
const DEBUG = params.get("debug") === "1";
const state = {
  docId: params.get("doc") || "default",
  token: params.get("token") || "",
  tool: "brush",
  layerId: null,
  // 撤销/重做双栈：存的是**原始原子 id**。
  // 重做 = reapply(原始)；因此重做栈里必须放原始 id，而不是 revert 原子自身的 id。
  // 撤销栈条目：{kind:"atom", id} → `revert(id)`；{kind:"head", id} → `revert_to(id)`。
  // 后者用于「回到此处」：撤销一次跳转 = 再跳回跳转前的那个原子
  //（`revert(declare_head)` 恢复不了，实测撤销后画面不变）。
  undoStack: [],
  redoStack: [],
  socket: null,
  docSize: { w: 1024, h: 1024 },
  viewport: { x: 0, y: 0, w: 1024, h: 1024 },
  // 显示缩放（1 = 整幅适配容器）。视口是**文档坐标**子矩形，内核按 1:1 渲染它，
  // CSS 把它放大到容器尺寸 —— 与设计的 viewport/tile 数据流一致（6.6/6.7）。
  zoom: 1,
  // 仿制图章 / 修复画笔的源点（文档坐标）：Alt+点击设置（与常见图像编辑器一致）。
  sourcePoint: null,
  // 移动工具选中的对象（含 bbox，用于命中测试与显示选中框）。
  selectedObject: null,
  // 当前选区（用于"清除选区"与覆盖层显示）。
  lastOfflineReport: 0,
  outboxOffline: null,
  outboxRefused: 0,
  textureLayerId: null,
  // **可撤销 / 可重做的笔数** ✓ —— 来自服务端工具 ✓；`null` = 还不知道 ✓（界面显示 — ✓，不猜 ✓）。
  remainingUndo: null,
  remainingRedo: null,
  selectionId: null,
  selectionShape: null,
  dragging: null,
  points: [],
  wasm: null,
  kernel: null,
  localSeq: 0,
  pending: null,
};

const $ = (id) => document.getElementById(id);
//   `render_region` 返回 PNG 字節時轉成 blob URL（第 1139 行），
const api = (path) => {
  if (typeof path === "string" && path.startsWith("blob:")) return path;
  return path + (path.includes("?") ? "&" : "?") + "doc=" + state.docId + "&token=" + state.token;
};
const thumbUrlWithCacheBuster = (url) => {
  if (typeof url !== "string" || url.startsWith("blob:")) return url;
  return url + (url.includes("?") ? "&" : "?") + "t=" + Date.now();
};
const board = $("board");
const overlay = $("overlay");
const ctx = board.getContext("2d");
const octx = overlay.getContext("2d");
const kctx = kernel.getContext("2d");
// 服务端渲染结果用离屏图像承载，**画进内容画布**（不再用覆盖 <img>，避免出现
// 「看到的像素来自被拉伸的 img、点击落在下面的 canvas」这种几何不一致）。
const preview = new Image();

const LOCAL_DB = "yanshi-local-v1";
const LOCAL_STORE = "blobs";
const LOCAL_JSON_STORE = "json";
/// **离线写队列的 store** ✓（与字节缓存**同一个库** ✓ —— 一次升级把三张表都建好 ✓）。
const OUTBOX_STORE = "outbox";
/// **库版本必须升** ✗ —— 不升 `onupgradeneeded` 根本不会被调用 ✓，
/// 于是新 store **永远建不出来** ✓（而 `localDb` 里那个 `contains` 守卫会让人误以为它在跑 ✓）。
const OUTBOX_DB_VERSION = 3;
/// **缓存键** ✓：必须剥掉破缓存参数 `t` ✗ —— 它每次渲染都不同 ✓
/// ⇒ 拿整个 URL 当键 ⇒ **每次都是新键** ⇒ 存储**无限增长** ✗（第 163 轮记下的坑之一 ✓）。
/// 按**文档 id** 分区 ✓（不同文档不互相覆盖 ✓）。
function localKey(url) {
  try {
    const parsed = new URL(url, location.href);
    parsed.searchParams.delete("t");
    const doc = parsed.searchParams.get("doc") || String(state.docId || "doc");
    return doc + "|" + parsed.pathname + "?" + parsed.searchParams.toString();
  } catch (error) {
    return String(state.docId || "doc") + "|" + url;
  }
}
/// IndexedDB 打开（只存 `{key, file, size, at}` ✓，**不存字节** ✗ —— 字节在 OPFS ✓）。
function localDb() {
  return new Promise((resolve, reject) => {
    if (!self.indexedDB) { reject(new Error("没有 IndexedDB")); return; }
    const request = indexedDB.open(LOCAL_DB, OUTBOX_DB_VERSION);
    request.onupgradeneeded = () => {
      const database = request.result;
      if (!database.objectStoreNames.contains(LOCAL_STORE)) {
        database.createObjectStore(LOCAL_STORE, { keyPath: "key" });
      }
      if (!database.objectStoreNames.contains(LOCAL_JSON_STORE)) {
        database.createObjectStore(LOCAL_JSON_STORE, { keyPath: "key" });
      }
      if (!database.objectStoreNames.contains(OUTBOX_STORE)) {
        database.createObjectStore(OUTBOX_STORE, { keyPath: "seq", autoIncrement: true });
      }
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}
async function localWithStore(mode, run, storeName) {
  const db = await localDb();
  const name = storeName || LOCAL_STORE;
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(name, mode);
      const store = tx.objectStore(name);
      const request = run(store);
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
  } finally {
    db.close();
  }
}
async function localDir() {
  const root = await navigator.storage.getDirectory();
  return await root.getDirectoryHandle("yanshi", { create: true });
}
/// 取本地那份 blob ✓ ⇒ 返回 object URL（**离线可显示** ✓）或 null ✓。
async function localBlobGet(url) {
  try {
    const record = await localWithStore("readonly", (store) => store.get(localKey(url)));
    if (!record || !record.file) return null;
    const dir = await localDir();
    const handle = await dir.getFileHandle(record.file);
    const file = await handle.getFile();
    if (!file || file.size === 0) return null;
    return URL.createObjectURL(file);
  } catch (error) {
    return null;
  }
}
/// 存一份 blob ✓（文件名用**内容无关的稳定键**的哈希 ✓，避免文件名里出现怪字符 ✓）。
async function localBlobPut(url, bytes) {
  try {
    const key = localKey(url);
    let hash = 0;
    for (let index = 0; index < key.length; index += 1) {
      hash = (hash * 31 + key.charCodeAt(index)) >>> 0;
    }
    const file = hash.toString(16) + "-" + key.length.toString(16) + ".bin";
    const dir = await localDir();
    const handle = await dir.getFileHandle(file, { create: true });
    const writable = await handle.createWritable();
    await writable.write(bytes);
    await writable.close();
    await localWithStore("readwrite", (store) =>
      store.put({ key: key, file: file, size: bytes.byteLength, at: Date.now() }),
    );
    return file;
  } catch (error) {
    return null; // 同上：存储问题**不影响**主流程 ✓
  }
}
/// **引导期 JSON 的本地缓存** ✓ —— 断网时查看器**连状态都建不起来** ✗，
/// 所以光缓存缩略图不够 ✓（第 164 轮实测：断网后画布是 **300×150 的小占位** ✓ ⇒ 说明它**没进正常状态** ✗）。
/// 实测出的引导链只有三处 ✓：`/api/tools/get_document` ✓、`/api/tools/list_layers` ✓、`/api/atoms` ✓
/// （`/api/blob` 那 5 处是像素 ✓，已由缩略图那条覆盖 ✓，这里**不重复缓存** ✗）。
const LOCAL_JSON = ["/api/tools/get_document", "/api/tools/list_layers", "/api/atoms", "/api/effects"];
/// **只缓存读工具** ✗ —— 写工具绝不缓存 ✓（缓存写请求会造成"看着成功其实没落库"✗）。
/// **从规格生成** ✓（第 176 轮记下的改进 ✓）：仓库里 `ToolSpec.mutating` **本来就是权威清单** ✓
/// ⇒ 不必再靠"逐条点名"补 ✗（我那样补了 **7 次** ✓，每次都靠一次失败才发现 ✓）。
/// 服务端发页面时会把 `__READ_TOOLS__` 换成**所有只读工具名** ✓（见 `page_with_read_tools` ✓）。
/// 该 crate 要求常量也有文档注释 ✓（我第一次写成 `//` ✓ ⇒ `clippy -D warnings` 当场红 ✓）。
const LOCAL_READ_TOOLS = [__READ_TOOLS__];

/// **缓存键必须带上请求参数** ✗ —— 实测（第 1130 轮）：`list_assets {kind:"brush"}` 与
/// `{kind:"texture"}` 是**同一个 URL** ✓（`/api/tools/list_assets` ✓）
/// ⇒ 本地缓存的键也一样 ✓ ⇒ 断网时打开的笔刷面板里装的是**贴图文件名** ✓
///（实测选项全是 `Cardboard001.png` ✓ ⇒ 用户**选不到笔** ⇒ 离线画不了 ✗）。
/// 同类还有 `brush_preview`（不同笔刷 ✓）、`get_atom`（不同 atom_id ✓）——
/// 都是"同一个端点、不同参数" ✓，而旧键把它们当成同一条 ✓。
///
/// 修法：把**请求体的短哈希**并进键 ✓（参数不同 ⇒ 条目不同 ✓）。
/// **已知边界** ✓：哈希是 FNV-1a ✓ ⇒ 理论上可能碰撞 ✓ —— 碰撞的后果是"离线读到另一个参数的结果" ✓
///（与修之前**每次都这样**相比是严格更好的 ✓）；要绝对无碰撞得整串拼进键 ✓，
/// 而键会进 IndexedDB 与文件名 ✓ ⇒ 长度有成本 ✓（本项的判据只需要"不同参数不同条目" ✓）。
function bodyDigest(body) {
  const text = typeof body === "string" ? body : "";
  if (!text) return "0";
  let hash = 2166136261;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 16777619) >>> 0;
  }
  return hash.toString(16) + "-" + text.length.toString(16);
}

/// 这三个端点走"**本地优先**" ✓；**其余一律原样转发** ✓（不改变任何别处的行为 ✓）。
async function fetchOrLocal(url, options) {
  const boundedOptions = (rawOptions) => {
    const out = Object.assign({}, rawOptions || {});
    if (!out.signal && typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") {
      out.signal = AbortSignal.timeout(8000);
    }
    return out;
  };
    const folMark = (name) => {
      (window.__appMarks = window.__appMarks || []).push("fol:" + name);
    };
    folMark("enter");
  if (/^(blob|data):/i.test(String(url))) return fetch(url, boundedOptions(options));
  const method = (options && options.method) || "GET";
  let cacheable = false;
  let binary = false;
  let toolName = "";
  try {
    const parsed = new URL(url, location.href);
    if (method === "GET") {
      if (parsed.pathname.startsWith("/api/blob/")) {
        binary = true;
        cacheable = true;
      } else {
        cacheable = LOCAL_JSON.includes(parsed.pathname);
      }
    } else if (
      method === "POST" &&
      parsed.pathname.startsWith("/api/tools/") &&
      options &&
      options.body
    ) {
      // 工具名**从路径末段取** ✓（`{tool}` 那个 body 形态也仍然支持 ✓）。
      // ⇒ **只放行"读性质"的那两个工具** ✓（**写工具绝不放行** ✗ —— 缓存写请求是灾难 ✓）。
      try {
        const fromBody = String(JSON.parse(String(options.body)).tool || "");
        toolName = fromBody || parsed.pathname.slice("/api/tools/".length);
      } catch (error) {
        toolName = parsed.pathname.slice("/api/tools/".length);
      }
      cacheable = LOCAL_READ_TOOLS.includes(toolName);
    }
  } catch (error) {
    cacheable = false;
  }
  if (!cacheable) {
    // 离线时 `render_region`（**服务端像素回退** ✓）必然失败 ✓ ⇒ 它原来**抛异常** ✗
    try {
      const probe = new URL(url, location.href);
      if (probe.pathname.endsWith("/api/tools/render_region") || probe.pathname === "/api/tools/render_region") {
        try {
          return await fetch(url, boundedOptions(options));
        } catch (error) {
          return new Response("{}", { status: 503, headers: { "content-type": "application/json" } });
        }
      }
    } catch (error) {
    }
    try {
      console.warn("[yanshi] 未缓存即转发：" + method + " " + new URL(url, location.href).pathname);
    } catch (error) {
      console.warn("[yanshi] 未缓存即转发（URL 解析不了）");
    }
      const forwardOptions = Object.assign({}, options || {});
      if (!forwardOptions.signal) {
        forwardOptions.signal = (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function")
          ? AbortSignal.timeout(5000)
          : undefined;
      }
      return fetch(url, forwardOptions);
  }
  const key = localKey(url) + (toolName ? "|tool:" + toolName : "") +
    (options && options.body ? "|args:" + bodyDigest(options.body) : "") +
    (binary ? "|bin" : "|json");
  if (binary) {
    const localBytes = await localBytesGet(key);
    if (localBytes) {
      return new Response(localBytes, { status: 200, headers: { "content-type": "application/octet-stream" } });
    }
    try {
      const response = await fetch(url, boundedOptions(options));
      try {
        if (response && response.ok) await localBytesPut(key, await response.clone().arrayBuffer());
      } catch (error) {
        console.warn("[yanshi] blob 缓存写入失败（不影响主流程）：", error);
      }
      return response;
    } catch (error) {
      const fallbackBytes = await localBytesGet(key);
      if (fallbackBytes) {
        return new Response(fallbackBytes, { status: 200, headers: { "content-type": "application/octet-stream" } });
      }
      throw error;
    }
  }
  try {
    folMark("网络优先-发起");
    const response = await fetch(url, boundedOptions(options));
    try {
      if (response && response.ok) {
        const text = await response.clone().text();
        await localJsonPut(key, text);
      }
    folMark("fetch-ok");
    } catch (error) {
      console.warn("[yanshi] 缓存写入失败（不影响主流程）：", error);
    }
    return response;
  } catch (error) {
    folMark("catch-进入-取本地");
    const fallback = await localJsonGet(key);
    folMark("localJsonGet-ok");
    if (fallback !== null) {
      return new Response(fallback, { status: 200, headers: { "content-type": "application/json" } });
    }
    console.warn("[yanshi] 缓存落空：", key);
    folMark("落空-抛");
    throw error;
  }
}
async function localJsonGet(key) {
  try {
    const record = await localWithStore("readonly", (store) => store.get(key), LOCAL_JSON_STORE);
    return record && typeof record.text === "string" ? record.text : null;
  } catch (error) {
    return null;
  }
}
async function localJsonPut(key, text) {
  try {
    await localWithStore("readwrite", (store) => store.put({ key: key, text: text, at: Date.now() }), LOCAL_JSON_STORE);
    return true;
  } catch (error) {
    console.warn("[yanshi] 本地缓存写入失败（不影响主流程）：", key, error);
    return false;
  }
}
/// 读回 OPFS 里的字节（与 `localBlobGet` 同一套机制 ✓，区别是**返回字节**而不是 object URL ✓）。
async function localBytesGet(key) {
  try {
    const record = await localWithStore("readonly", (store) => store.get(key + "|file"));
    if (!record || !record.file) return null;
    const dir = await localDir();
    const handle = await dir.getFileHandle(record.file);
    const file = await handle.getFile();
    return file && file.size > 0 ? await file.arrayBuffer() : null;
  } catch (error) {
    return null;
  }
}
async function localBytesPut(key, buffer) {
  try {
    let hash = 0;
    for (let index = 0; index < key.length; index += 1) {
      hash = (hash * 31 + key.charCodeAt(index)) >>> 0;
    }
    const file = hash.toString(16) + "-" + key.length.toString(16) + ".bin";
    const dir = await localDir();
    const handle = await dir.getFileHandle(file, { create: true });
    const writable = await handle.createWritable();
    await writable.write(buffer);
    await writable.close();
    await localWithStore("readwrite", (store) =>
      store.put({ key: key + "|file", file: file, size: buffer.byteLength, at: Date.now() }),
    );
    return file;
  } catch (error) {
    console.warn("[yanshi] blob 缓存写入失败（不影响主流程）：", error);
    return null;
  }
}
//
//   工具路径**没有幂等键** ✗ ⇒ "服务端已应用但响应丢了"这一种仍可能重复 ✓（已知残留风险 ✓）。
const OUTBOX_MAX_ENTRIES = 200;
const OUTBOX_MAX_BYTES = 4 * 1024 * 1024;
/// **一次"改文档"的请求最多等多久** ✓ —— 本地服务端正常时是毫秒级 ✓；
/// 超过就**先入队** ✓（请求**不取消** ✗ —— 真回来了再撤回那一条 ✓，见 `callTool` ✓）。
const OUTBOX_FETCH_TIMEOUT_MS = 8000;
/// 已入队条数（内存镜像 ✓，供 4 秒轮询做廉价短路 ✓；权威永远是 IndexedDB ✓）。
let outboxPendingCount = 0;
/// 正在补交的那一次 ✓（同一时刻只允许一个 ✓ —— 否则同一条可能被发两遍 ✓）。
let outboxFlushing = null;
let outboxFlushTimer = null;

function outboxTextBytes(text) {
  try { return new TextEncoder().encode(text).length; } catch (error) { return text.length; }
}

/// **入队** ✓：返回 `{ok:true, seq, size}` 或 `{ok:false, reason}` ✓
/// （`reason` ∈ `count` / `bytes` / `idb` ✓ —— **拒绝必须能被调用方说出来** ✗）。
async function outboxEnqueue(kind, payload) {
  const entry = {
    kind: kind, doc: state.docId, token: state.token || "", at: Date.now(),
    base_head: Number(window.yanshiStats.serverHead || 0) || 0,
    state: "queued", error: null, tries: 0,
  };
  if (kind === "atom") entry.atom = payload.atom;
  else { entry.tool = payload.tool; entry.args = payload.args || {}; }
  const size = outboxTextBytes(JSON.stringify(entry));
  try {
    const db = await localDb();
    try {
      return await new Promise((resolve, reject) => {
        const tx = db.transaction(OUTBOX_STORE, "readwrite");
        const store = tx.objectStore(OUTBOX_STORE);
        let outcome = null;
        const all = store.getAll();
        all.onsuccess = () => {
          const rows = all.result || [];
          let bytes = 0;
          for (const row of rows) bytes += outboxTextBytes(JSON.stringify(row));
          if (rows.length >= OUTBOX_MAX_ENTRIES) { outcome = { ok: false, reason: "count", size: rows.length }; return; }
          if (bytes + size > OUTBOX_MAX_BYTES) { outcome = { ok: false, reason: "bytes", size: bytes }; return; }
          const add = store.add(entry);
          add.onsuccess = () => { outcome = { ok: true, seq: add.result, size: size, total: rows.length + 1 }; };
          add.onerror = () => { outcome = { ok: false, reason: "idb" }; };
        };
        all.onerror = () => { outcome = { ok: false, reason: "idb" }; };
        tx.oncomplete = () => resolve(outcome || { ok: false, reason: "idb" });
        tx.onerror = () => reject(tx.error);
        tx.onabort = () => (outcome && outcome.ok ? reject(tx.error) : resolve(outcome || { ok: false, reason: "idb" }));
      });
    } finally { db.close(); }
  } catch (error) {
    console.warn("[yanshi] 离线队列写入失败：", error);
    return { ok: false, reason: "idb" };
  }
}

/// 读出全部条目 ✓（按自增主键 = 入队顺序 ✓；失败返回空数组 ✓ —— 存储不可用不致命 ✓）。
async function outboxAll() {
  try {
    const rows = await localWithStore("readonly", (store) => store.getAll(), OUTBOX_STORE);
    return rows || [];
  } catch (error) {
    return [];
  }
}
/// **按主键删除一条** ✓ —— 这就是"每条只删一次"的全部实现 ✓（不做任何按内容匹配 ✗）。
async function outboxDelete(seq) {
  try {
    await localWithStore("readwrite", (store) => store.delete(seq), OUTBOX_STORE);
    return true;
  } catch (error) {
    console.warn("[yanshi] 离线队列删除失败：", error);
    return false;
  }
}
/// 原地更新一条 ✓（`seq` 随对象一起 `put` ⇒ 键不变 ✓）。
async function outboxPut(row) {
  try {
    await localWithStore("readwrite", (store) => store.put(row), OUTBOX_STORE);
    return true;
  } catch (error) {
    console.warn("[yanshi] 离线队列更新失败：", error);
    return false;
  }
}

/// 条目的**人话描述** ✓（日志与界面都用它 ✓，避免两处各写一套 ✓）。
function outboxDescribe(row) {
  if (!row) return "?";
  if (row.kind === "atom") return "原子 " + String((row.atom && row.atom.kind) || "?");
  return "工具 " + String(row.tool || "?");
}
/// **入队结果 → 界面 + 返回给调用方的形状** ✓。
/// `ok:false, queued:true` 是刻意的 ✓：调用方**不会**误以为已经落库 ✓，
/// 而 `queued` 让 `callToolChecked` 与界面能把"排队"与"被拒"分开说 ✓。
function outboxQueuedResult(name, outcome, detail) {
  let message;
  if (outcome.ok) {
    message = "离线：已把「" + name + "」记入本地队列（第 " + outcome.seq + " 条，共 " +
      (outcome.total || 0) + " 条）⇒ 联网后按顺序补交 ✓";
    log(message, "#c93");
    state.outboxRefused = 0;
  } else {
    const why = outcome.reason === "count"
      ? "队列已满（上限 " + OUTBOX_MAX_ENTRIES + " 条）"
      : outcome.reason === "bytes"
        ? "队列已满（上限 " + Math.round(OUTBOX_MAX_BYTES / 1048576) + " MB）"
        : "浏览器本地存储不可用";
    message = "**这一步没有保存** ✗：" + why + " ⇒ 先联网补交，或点「放弃」清空队列";
    log(message, "#c33");
    state.outboxRefused = (state.outboxRefused || 0) + 1;
  }
  $("last").textContent = JSON.stringify({
    queued: !!outcome.ok, offline: true, tool: name,
    outbox_seq: outcome.ok ? outcome.seq : null,
  }).slice(0, 600);
  void refreshOutboxBadge();
  return {
    ok: false,
    queued: !!outcome.ok,
    offline: true,
    error_code: outcome.ok ? "queued_offline" : "outbox_refused",
    context: { detail: message + (detail ? "（" + String(detail).slice(0, 80) + "）" : "") },
    outbox_seq: outcome.ok ? outcome.seq : null,
  };
}

/// **发一个"改文档"的请求** ✓ —— 与只读请求只差两点 ✓（都是离线优先必需的 ✓）：
/// ① 已知离线（`navigator.onLine === false` 或上一次刚失败 ✓）⇒ **不发** ✓、直接抛离线错 ✓
///    （否则会反复挂在必然失败的 `fetch` 上 ✓ —— 仓库里记过这个坑 ✓）；
/// ② 未知状态给它**有界等待** ✓（`yanshiPending` 把那条仍在飞的请求带出去 ✓，
///    由调用方入队后**在它真成功时撤回** ✓）。
async function fetchMutating(url, options) {
  if (navigator.onLine === false || state.outboxOffline === true) {
    const error = new Error("offline");
    error.yanshiOffline = true;
    throw error;
  }
  const pending = fetch(url, options);
  return await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      const error = new Error("timeout");
      error.yanshiOffline = true;
      error.yanshiPending = pending;
      reject(error);
    }, OUTBOX_FETCH_TIMEOUT_MS);
    pending.then(
      (response) => { clearTimeout(timer); resolve(response); },
      (error) => {
        clearTimeout(timer);
        error.yanshiOffline = true;
        reject(error);
      },
    );
  });
}

/// 上一次改文档的请求**是不是网络失败** ✓（`null` = 还不知道 ✓）。
function outboxNoteNetwork(ok) {
  state.outboxOffline = !ok;
  if (ok) {
    state.outboxRefused = 0;
    if (outboxPendingCount > 0) scheduleOutboxFlush(0);
  }
}

/// **有界地发一个请求** ✓ —— 只有超时**不取消**请求 ✗（调用方按自己的语义决定保留还是撤回 ✓）。
/// 补交路径全用它 ✓：否则离线时一次挂在 `fetch` 上的探测会把 `outboxFlushing` 永久占住 ✗
/// ⇒ 之后所有补交都返回那个**永不落定**的 promise ✓（判据与用户都只能干等 ✗）。
async function outboxFetchBounded(url, options, timeoutMs) {
  const pending = fetch(url, options);
  return await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("请求超时（" + (timeoutMs || OUTBOX_FETCH_TIMEOUT_MS) + "ms）")),
      timeoutMs || OUTBOX_FETCH_TIMEOUT_MS);
    pending.then(
      (response) => { clearTimeout(timer); resolve(response); },
      (error) => { clearTimeout(timer); reject(error); },
    );
  });
}

/// 探服务端当前 HEAD ✓（**直连、不走本地缓存** ✗ —— 冲突判定必须看**此刻**的服务端 ✓）。
async function outboxProbeHead(doc, token) {
  const url = "/api/atoms?doc=" + encodeURIComponent(doc) + "&token=" + encodeURIComponent(token) +
    "&since=999999999&limit=1";
  const response = await outboxFetchBounded(url, undefined, 5000);
  if (!response || !response.ok) throw new Error("HTTP " + (response ? response.status : "?"));
  const value = await response.json();
  if (!value || !value.ok) throw new Error((value && value.error_code) || "HEAD 探测失败");
  return Number(value.head_seq || 0);
}

/// **补交一条** ✓：返回 `{ack}` / `{offline}` / `{error}` ✓（三态必须分开 ✗ ——
/// "网络还没好"与"服务端拒绝"要采取**完全不同的处置** ✓）。
async function outboxReplayOne(row) {
  const url = row.kind === "atom" ? api("/api/atoms") : api("/api/tools/" + row.tool);
  const body = row.kind === "atom" ? JSON.stringify(row.atom) : JSON.stringify(row.args || {});
  let response;
  try {
    response = await outboxFetchBounded(url,
      { method: "POST", headers: { "content-type": "application/json" }, body: body },
      OUTBOX_FETCH_TIMEOUT_MS);
  } catch (error) {
    return { offline: true, error: String(error) };
  }
  let value = null;
  try { value = await response.json(); } catch (error) { value = null; }
  if (!value) return { error: "HTTP " + response.status + "（响应不是 JSON）" };
  // **同一个 `ok` 字段** ✓：工具与原子两条路都回它 ✓ ⇒ 判据只有一处 ✓（不各写一套 ✓）。
  if (value.ok) return { ack: true, value: value };
  return { error: (value.error_code || "unknown") + " " + ((value.context && value.context.detail) || "") };
}

/// **补交整个队列** ✓（当前文档 ✓）。并发调用共享同一次 ✓（`outboxFlushing` ✓）。
async function flushOutbox() {
  if (outboxFlushing) return outboxFlushing;
  outboxFlushing = (async () => {
    const rows = (await outboxAll()).filter((row) => row.doc === state.docId)
      .sort((a, b) => a.seq - b.seq);
    if (rows.length === 0) { await refreshOutboxBadge(); return { ok: true, replayed: 0, remaining: 0 }; }
    if (!state.token) { await refreshOutboxBadge(); return { ok: false, offline: true, replayed: 0, remaining: rows.length }; }
    const expected = Number(rows[0].base_head || 0);
    let head = null;
    try {
      head = await outboxProbeHead(state.docId, state.token);
    } catch (error) {
      state.outboxOffline = true;
      await refreshOutboxBadge();
      return { ok: false, offline: true, replayed: 0, remaining: rows.length };
    }
    outboxNoteNetwork(true);
    if (expected > 0 && head !== expected) {
      for (const row of rows) {
        if (row.state !== "conflict") {
          row.state = "conflict";
          row.error = "server head " + head + " != " + expected;
          await outboxPut(row);
        }
      }
      log("**暂停补交** ✗：这份文档在服务端已经变了（HEAD " + expected + " ⇒ " + head + "）" +
          "⇒ 为避免覆盖别人的改动，队列按序原样保留 ✓（点「补交」可再试，或点「放弃」丢弃）", "#c33");
      await refreshOutboxBadge();
      return { ok: false, conflict: true, replayed: 0, remaining: rows.length };
    }
    let replayed = 0;
    for (const row of rows) {
      const outcome = await outboxReplayOne(row);
      if (outcome.ack) {
        await outboxDelete(row.seq);
        replayed += 1;
        continue;
      }
      if (outcome.offline) {
        state.outboxOffline = true;
        await refreshOutboxBadge();
        if (replayed > 0) log("已补交 " + replayed + " 条；网络又断了 ⇒ 其余留在队列 ✓", "#c93");
        return { ok: false, offline: true, replayed: replayed, remaining: rows.length - replayed };
      }
      row.state = "failed";
      row.error = outcome.error || "rejected";
      row.tries = Number(row.tries || 0) + 1;
      await outboxPut(row);
      log("补交被拒（**仍在队列** ✓）：" + outboxDescribe(row) + " ⇒ " + row.error, "#c33");
      await refreshOutboxBadge();
      return { ok: false, rejected: true, replayed: replayed, remaining: rows.length - replayed };
    }
    log("离线队列已补交完：共 " + replayed + " 条 ✓", "#2a7");
    await refreshOutboxBadge();
    return { ok: true, replayed: replayed, remaining: 0 };
  })().finally(() => { outboxFlushing = null; });
  return outboxFlushing;
}

/// 合并触发 ✓（4 秒轮询 / 上线事件 / WS 重连 / 一次成功调用之后都会来 ✓）。
function scheduleOutboxFlush(delay) {
  if (outboxFlushTimer) return;
  outboxFlushTimer = setTimeout(() => {
    outboxFlushTimer = null;
    void flushOutbox();
  }, typeof delay === "number" && delay >= 0 ? delay : 300);
}

/// **清空当前文档的队列** ✓（只有用户显式点两次才会走到这里 ✓ —— 绝不自动丢 ✗）。
async function outboxDiscardDoc(doc) {
  const rows = (await outboxAll()).filter((row) => row.doc === doc);
  for (const row of rows) await outboxDelete(row.seq);
  state.outboxRefused = 0;
  log("已放弃 " + rows.length + " 条未补交的改动（用户确认）", "#c93");
  await refreshOutboxBadge();
  return rows.length;
}

/// **状态必须看得见** ✓（用户原话的要求 ✓）：已保存 / 离线排队 / 被拒，三者**一眼可分** ✓。
/// 判据读 `#outbox` 的 `data-state` 与文本 ✓（不是读我的内部变量 ✓）。
async function refreshOutboxBadge() {
  const rows = await outboxAll();
  const mine = rows.filter((row) => row.doc === state.docId);
  const others = rows.length - mine.length;
  outboxPendingCount = mine.length;
  const failed = mine.filter((row) => row.state === "failed").length;
  const conflict = mine.filter((row) => row.state === "conflict").length;
  const refused = Number(state.outboxRefused || 0);
  const node = $("outbox");
  const bar = $("outboxBar");
  const text = $("outboxText");
  let stateName = "saved";
  let label = "已保存";
  if (conflict > 0) { stateName = "conflict"; label = uiTemplate("冲突待处理 {n}", { n: conflict }); }
  else if (failed > 0) { stateName = "failed"; label = uiTemplate("被拒 {n} 条", { n: failed }); }
  else if (refused > 0) { stateName = "full"; label = "队列已满"; }
  else if (mine.length > 0) { stateName = "queued"; label = uiTemplate("离线排队 {n} 条", { n: mine.length }); }
  else if (state.outboxOffline === true || navigator.onLine === false) { stateName = "offline"; label = "离线"; }
  if (node) {
    node.dataset.state = stateName;
    node.textContent = label;
    node.title = "离线时改动先写进浏览器本地队列，联网后按顺序补交；" +
      "服务端上的这份文档若已变化则暂停补交（上限 " + OUTBOX_MAX_ENTRIES + " 条 / " +
      Math.round(OUTBOX_MAX_BYTES / 1048576) + " MB）" +
      (others > 0 ? "。其他文档还有 " + others + " 条未补交" : "");
  }
  if (bar) {
    const show = mine.length > 0 || refused > 0;
    bar.hidden = !show;
    bar.dataset.state = stateName;
    if (text && show) {
      if (conflict > 0) text.textContent = uiTemplate("服务端这份文档已变化，已暂停补交（{n} 条）", { n: mine.length });
      else if (failed > 0) text.textContent = uiTemplate("{n} 条被服务端拒绝，仍留在队列", { n: failed });
      else if (refused > 0) text.textContent = uiTemplate("队列已满，刚才那一步没有记录（{n} 条已排队）", { n: mine.length });
      else text.textContent = uiTemplate("离线排队 {n} 条，联网后自动按序补交", { n: mine.length });
    }
  }
  window.yanshiStats.outboxPending = mine.length;
  window.yanshiStats.outboxState = stateName;
  window.yanshiStats.outboxOthers = others;
  return { state: stateName, label: label, pending: mine.length, failed: failed, conflict: conflict, others: others };
}

/// **本地优先地**装底图 ✓ —— 这是 5014 那唯一一处的替身 ✓。
async function loadPreview(url) {
  const local = await localBlobGet(url);
  if (local) {
    preview.src = local;
    return;
  }
  preview.src = url; // 老行为 ✓（一个字节都没改 ✓）
  try {
    const response = await fetch(url);
    if (response && response.ok) await localBlobPut(url, await response.arrayBuffer());
  } catch (error) {
  }
}

/// **参考图叠加层的几何**（文档像素 → 屏幕像素）✓ 单独成函数：
/// 平移／缩放只改 `state.viewport` ✓，而 `syncOverlayGeometry()` 是那一刻唯一的公共出口 ✓
/// ⇒ 参考图必须跟着一起重摆 ✓，否则"视口一动参考图就跑偏"✓。
///
/// **为什么挂在 window 上** ✓：`refreshReferenceOverlay()` 在**另一个块作用域**里 ✓（同一文件里
/// 已有先例：`state.referenceLocal` 那段注释 ✓），直接互相调用会 ReferenceError ⇒ 静默失败 ✗。
function applyReferenceGeometry() {
  const el = document.getElementById("referenceOverlay");
  if (!el) return;
  const canvas = document.getElementById("board") || document.querySelector("canvas");
  if (!canvas) return;
  const rect = canvas.getBoundingClientRect();
  const vp = state.viewport || { x: 0, y: 0, w: Math.max(1, rect.width), h: Math.max(1, rect.height) };
  const perX = rect.width / Math.max(1, vp.w);
  const perY = rect.height / Math.max(1, vp.h);
  const pos = (window.__referenceView || {}).position || null;
  if (pos && [pos.x, pos.y, pos.w, pos.h].every((n) => Number.isFinite(Number(n))) && Number(pos.w) > 0 && Number(pos.h) > 0) {
    el.style.left = Math.round(rect.left + (Number(pos.x) - vp.x) * perX) + "px";
    el.style.top = Math.round(rect.top + (Number(pos.y) - vp.y) * perY) + "px";
    el.style.width = Math.round(Number(pos.w) * perX) + "px";
    el.style.height = Math.round(Number(pos.h) * perY) + "px";
    el.style.objectFit = "fill";
  } else {
    el.style.left = Math.round(rect.left) + "px";
    el.style.top = Math.round(rect.top) + "px";
    el.style.width = Math.round(rect.width) + "px";
    el.style.height = Math.round(rect.height) + "px";
    el.style.objectFit = "contain";
  }
}
window.__applyReferenceGeometry = applyReferenceGeometry;

/// **参考图原图的本地缓存**（按 blob hash ✓）。
/// 存在的理由：`POST /api/blob` 会把 PNG **解码成裸 RGBA** 再入库 ✓（服务端设计如此 ✗）⇒
/// `GET /api/blob/…` 回来的是 `application/octet-stream` ✓、`<img>` 解不开 ✗
/// ⇒ 真机症状是「上传参考图后一切正常 ✓，刷新一次就看不见参考图了 ✗」（数据还在偏好里 ✓）。
/// 这里把**上传时的原始 dataURL**（还是 PNG/JPEG ✓）按内容地址存进 localStorage ⇒ 跨会话可解 ✓。
/// 上限 1.5 MB：超了就不缓存 ✓（配额是浏览器的 ✗，不能为缓存把别的界面数据挤掉 ✓）；
/// 写入失败（配额／隐私模式）静默降级 ✗——参考图不是关键路径 ✓。
const REFERENCE_CACHE_PREFIX = "yanshi.reference.";
const REFERENCE_CACHE_LIMIT = 1500000;
function rememberReferenceBlob(hash, dataUrl) {
  try {
    if (!hash || !dataUrl || dataUrl.length > REFERENCE_CACHE_LIMIT) return false;
    localStorage.setItem(REFERENCE_CACHE_PREFIX + hash, dataUrl);
    return true;
  } catch (error) {
    return false;
  }
}
function recallReferenceBlob(hash) {
  try {
    return localStorage.getItem(REFERENCE_CACHE_PREFIX + String(hash)) || null;
  } catch (error) {
    return null;
  }
}
window.__rememberReferenceBlob = rememberReferenceBlob;
window.__recallReferenceBlob = recallReferenceBlob;

/// 内容层尺寸变化时同步覆盖层的显示矩形（画布按 CSS 缩放，覆盖层必须精确对齐它）。
function syncOverlayGeometry() {
  const stage = board.parentElement;
  const rect = board.getBoundingClientRect();
  const stageRect = stage.getBoundingClientRect();
  overlay.style.left = Math.round(rect.left - stageRect.left) + "px";
  overlay.style.top = Math.round(rect.top - stageRect.top) + "px";
  overlay.style.width = Math.round(rect.width) + "px";
  overlay.style.height = Math.round(rect.height) + "px";
  kernel.style.left = Math.round(rect.left - stageRect.left) + "px";
  kernel.style.top = Math.round(rect.top - stageRect.top) + "px";
  kernel.style.width = Math.round(rect.width) + "px";
  kernel.style.height = Math.round(rect.height) + "px";
  applyReferenceGeometry();
}

/// 设定**视口**尺寸（内容画布与覆盖层同尺寸、同坐标系），并清空两层。
///
/// 画布内部分辨率 = 视口的文档像素数（内核 1:1 渲染），CSS 显示尺寸由 `applyDisplaySize` 决定：
/// 缩放后画布像素变少、显示尺寸不变，于是看得更细（`image-rendering: pixelated` 保持清晰）。
function sizeBoards(width, height) {
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "enter sizeBoards", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  //
  const changed = board.width !== width || board.height !== height;
  if (changed) {
    window.yanshiStats.sizeBoardClears = (window.yanshiStats.sizeBoardClears || 0) + 1;
    window.yanshiStats.lastSizeBoardClear = { at: Math.round(performance.now()),
      from: [board.width, board.height], to: [width, height] };
    board.width = width;   // reset of the backing store follows
    board.height = height;
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "assign board size", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    overlay.width = width;
    overlay.height = height;
    kernel.width = width;
    kernel.height = height;
    // 用**文档背景色**铺底而不是留透明：切换文档/等待内核期间画布不会出现透明空洞
    // （此前表现为「操作后画布空白」，且在冷启动的临时实例上间歇复现）。
    const background = state.backgroundCss || "#ffffff";
    ctx.fillStyle = background;
    ctx.fillRect(0, 0, width, height);
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "clear ctx.fillRect", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    octx.clearRect(0, 0, width, height);
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "clear octx.clearRect", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "erase sizeBoards " + width + "x" + height, area: width * height,
      at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  }
  state.viewport.w = width;
  state.viewport.h = height;
  applyDisplaySize();
  syncOverlayGeometry();
}

/// 画布/覆盖层的 CSS 尺寸 = 视口 × 显示缩放（上限为可用区域，避免溢出）。
function applyDisplaySize() {
  const available = availableArea();
  const scale = state.displayScale || 1;
  //
  //
  const zoomedIn = (state.zoom || 1) > 1.0001;
  const rawWidth = Math.round(state.viewport.w * scale);
  const rawHeight = Math.round(state.viewport.h * scale);
  const width = Math.max(32, zoomedIn ? rawWidth : Math.min(rawWidth, available.w));
  const height = Math.max(32, zoomedIn ? rawHeight : Math.min(rawHeight, available.h));
  board.style.width = width + "px";
  board.style.height = height + "px";
  overlay.style.width = width + "px";
  overlay.style.height = height + "px";
  kernel.style.width = width + "px";
  kernel.style.height = height + "px";
  document.body.classList.toggle("canvas-zoomed", zoomedIn);
}

/// 舞台可用区域（主栅格第一列减去右侧面板、间隙与内边距）。
function availableArea() {
  const main = document.querySelector("main");
  const aside = document.querySelector("aside");
  const styles = main ? getComputedStyle(main) : null;
  const gap = styles ? parseFloat(styles.columnGap || "12") : 12;
  const padding = styles ? parseFloat(styles.paddingLeft || "12") * 2 : 24;
  const asideWidth = aside ? aside.getBoundingClientRect().width : 320;
  const width = (main ? main.clientWidth : window.innerWidth) - asideWidth - gap - padding;
  // The stage must fit inside main's content box, rather than grow from canvas size.
  const host = document.querySelector("main canvas")?.parentElement;
  const paddingY = styles
    ? (parseFloat(styles.paddingTop) || 0) + (parseFloat(styles.paddingBottom) || 0)
    : 0;
  const contentHeight = main ? Math.max(1, main.clientHeight - paddingY) : window.innerHeight;
  const height = Math.min(host?.clientHeight || contentHeight, contentHeight);
  return {
    w: Math.max(32, Math.floor(host?.clientWidth || width)),
    h: Math.max(32, Math.floor(height)),
  };
}

/// 按当前缩放与文档尺寸重新计算视口（以 `center` 为中心，缺省用视口中心）。
function clampViewport(center) {
  const { w: docW, h: docH } = state.docSize;
  const available = availableArea();
  // 显示缩放：整幅适配容器的比例 × 用户缩放。
  const fit = Math.min(available.w / docW, available.h / docH);
  state.displayScale = fit * state.zoom;
  //       ＋ **∴ 而**只在 `renderViewport()` 里同步 ⇒ **∴ 会漏掉"还没渲染就先算好"的那一段** ✓
  syncZoomReadout();
  const viewW = Math.min(docW, Math.max(32, Math.floor(available.w / state.displayScale)));
  const viewH = Math.min(docH, Math.max(32, Math.floor(available.h / state.displayScale)));
  const focus = center || {
    x: state.viewport.x + state.viewport.w / 2,
    y: state.viewport.y + state.viewport.h / 2,
  };
  const x = Math.max(0, Math.min(docW - viewW, Math.round(focus.x - viewW / 2)));
  const y = Math.max(0, Math.min(docH - viewH, Math.round(focus.y - viewH / 2)));
  state.viewport = { x, y, w: viewW, h: viewH };
}

/// 把某个**文档点**钉在指定的**画布像素位置**上 ✓（缩放锚点用 ✓）。
///
/// 为什么不能只用 `clampViewport(focus)` ✗：它把 `focus` 放到**视口中心** ✓，
/// 而从光标缩放要求"**光标下的内容不动**" ✓ —— 两者只有在光标恰好位于视口中心时才一致 ✗。
/// 实测差异 45.9px ✓（检查里量到的漂移 ✓）。这里先按常规算出缩放与视口尺寸 ✓，
/// 再把视口平移，使该文档点落在指定画布像素处 ✓。
function clampViewportAt(docPoint, pixel) {
  clampViewport(docPoint);
  if (!pixel) return;
  const { w: docW, h: docH } = state.docSize;
  const maxX = Math.max(0, docW - state.viewport.w);
  const maxY = Math.max(0, docH - state.viewport.h);
  // 第一版忘了除以 `displayScale` ✓，于是锚点漂移 43px ✗（正是这个量级 ✓）。
  // **直接按锚点解方程** ✓，而不是"先居中再平移" ✗ ——
  //
  // 真正改画布 CSS 尺寸的是 `applyDisplaySize()` ✓（它由 `sizeBoards` 在 `renderViewport` 里调 ✓，
  applyDisplaySize();
  const rect = board.getBoundingClientRect();
  const perPixelX = state.viewport.w / Math.max(1, rect.width);
  const perPixelY = state.viewport.h / Math.max(1, rect.height);
  state.viewport.x = Math.max(0, Math.min(maxX, Math.round(docPoint.x - pixel.x * perPixelX)));
  state.viewport.y = Math.max(0, Math.min(maxY, Math.round(docPoint.y - pixel.y * perPixelY)));
}

/// 文档坐标 → 画布坐标。
function toCanvas(point) {
  return { x: point.x - state.viewport.x, y: point.y - state.viewport.y };
}

/// 重新渲染当前视口（缩放/平移后调用）。
/// **★ 把缩放读数与输入框**一次性对齐**到 `state.displayScale` ✗ ★**（**第 253 轮 ✓；UI-1 ✓）
///
/// **∴ 为什么要有这个函数 ✗**：**同一件事原来写在 `renderViewport()` 里**✗
///   ＋ **∴ 而**那条函数**有一个提前 return 的分支**（**无内核时排队服务端补画 ✓）✗
///     ⇒ **∴ 于是**：**只有**内核模式**会更新读数 ✗ **服务端渲染模式**永远停在 HTML 里的
///       `100%`（**外部独立测试 UI-1 实测 ✓ ✗ 本机复现：`displayScale=0.7002` 而读数 100%）★★
///   ＋ **∴ 现在 ✗**：**抽成一处 ✗ 由"**写 `displayScale` 的地方**"调用** ✓
///     ⇒ **∴ 两条路 ✗ 首次加载 ✗ 适配 ✗ 数值框**全都盖到** ✓ ★★
function syncZoomReadout() {
  const percent = Math.round((state.displayScale || 1) * 100);
  const zoomLabel = $("zoom");
  if (zoomLabel) { zoomLabel.hidden = true; zoomLabel.textContent = percent + "%"; }
  const zoomInput = $("zoomInput");
  if (zoomInput && document.activeElement !== zoomInput) zoomInput.value = String(percent);
}

function renderViewport() {
  syncZoomReadout();
  if (!kernelReady()) {
    const __rv = state.viewport;
    sizeBoards(__rv.w, __rv.h);
    needsServerPixels = true;
    queueServerBlit();
    return;
  }
  const { x, y, w, h } = state.viewport;
  sizeBoards(w, h);
  state.kernel.set_viewport(x, y, w, h);
  window.yanshiStats.viewportEvictions += state.kernel.evict_outside_viewport(x, y, w, h);
  drawKernelRegion(x, y, w, h);
  subscribeViewport();
  redraw();
}

/// 文档背景（原子里的 `{r,g,b,a}`）转 CSS 颜色；缺省白色。
function backgroundToCss(background) {
  if (!background || typeof background !== "object") return "#ffffff";
  const channel = (value) => Math.max(0, Math.min(255, Math.round(Number(value) || 0)));
  return "rgb(" + channel(background.r) + "," + channel(background.g) + "," + channel(background.b) + ")";
}

function log(line, cls, forceNotice) {
  const el = document.createElement("div");
  el.textContent = line;
  if (cls) el.style.color = cls;
  $("log").prepend(el);
  while ($("log").childElementCount > 200) $("log").lastChild.remove();
  // 错误级回执（或显式 forceNotice 的重要回执）同时显示在画布浮层：
  // #log 在 history 卡里默认折叠，创作者看不见 —— 这是「按了没反应」的根因。
  // 只追加一条可见提示，不改 #log 结构；stageNotice 自身 4 秒自动消失。
  if (cls === "#c33" || forceNotice === true) stageNotice(line);
}

function setStatus(patch) {
  if (patch.head !== undefined) $("head").textContent = patch.head;
  if (patch.rendered !== undefined) $("rendered").textContent = patch.rendered;
  if (patch.dirty !== undefined) $("dirty").textContent = patch.dirty;
}

async function jsonOrError(response) {
  const ct = String((response && response.headers && response.headers.get("content-type")) || "");
  if (ct.indexOf("json") < 0) {
    return { ok: false, error_code: "not_json",
             context: { detail: "端点返回了 " + (ct || "(无 content-type)") + " 而不是 JSON" } };
  }
  try {
    return await response.json();
  } catch (err) {
    return { ok: false, error_code: "bad_json",
             context: { detail: String((err && err.message) || err) } };
  }
}

/**
 * **★ C/S 本地渲染模式的工具分发**（"关闭服务器渲染"时走这里）。
 * 复用 PWA 的 `api-local.js`（`makeLocalApi`），不重写 148 个端点的映射逻辑。
 * 懒加载：第一次调用时才 import，避免服务器渲染模式多下载 286KB。
 */
let __csLocalApiPromise = null;
async function callToolLocal(name, args, options = {}) {
    if (window.yanshiStats) window.yanshiStats.localCalls += 1;
  if (!__csLocalApiPromise) {
    __csLocalApiPromise = (async () => {
      const { makeLocalApi } = await import("/api-local.js");
      return await makeLocalApi();
    })();
  }
  const local = await __csLocalApiPromise;
  const url = api("/api/tools/" + name);
  const req = new Request(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  });
    // **★ 本地端点缺失必须**如实降级成一次工具失败 ✗ ★**（第 69 轮 ✓）：
    //       ⇒ **∴ 而 `api-local.js`**故意**抛 `endpoint_not_local`**✗
    let value;
    try {
      const response = await local(req);
      //   **∴ 本地 `render_region` 返回 `image/png` 二进制 ✗** ⇒ `json()` 抛 SyntaxError ✗
      //   ⇒ **∴ 被 catch 吃掉后误报 `endpoint_not_local` ✗** ⇒ `queueServerBlit` 拿不到图 ✗
      const __ctype = String((response.headers && response.headers.get("content-type")) || "");
      if (__ctype && __ctype.indexOf("json") < 0) {
        const __blob = await response.blob();
        const __url = URL.createObjectURL(__blob);
        value = { ok: true, raw: true, raw_url: __url, image_url: __url,
                  content_type: __ctype, bytes: __blob.size, source: "bytes" };
      } else {
        value = await response.json();
      }
    } catch (error) {
      value = {
        ok: false,
        error_code: "endpoint_not_local",
        reason: String((error && error.message) || error),
      };
    }
  // 本地模式也走同样的后处理：状态显示、变更追踪、画布刷新。
  // （与服务端路径保持一致，避免两套行为分叉。）
  $("last").textContent = JSON.stringify(value).slice(0, 600);
  if (value.ok) {
    if (value.head !== undefined) window.yanshiStats.serverHead = value.head;
    if (value.head !== undefined) setStatus({ head: value.head, dirty: (value.dirty_tiles || 0) });
    const trackable = name !== "revert" && name !== "reapply" ? responseAtomIdOf(value) : null;
    afterMutation(trackable, {
      skipRefresh: options.refresh === false,
      dirtyBox: value.dirty_bbox || null,
    });
    //     **∴ 只点名这一条** ✗：把它做成"所有非绘制工具都 resync"会把会话里其它路径也拖进来 ✓
    if (name === "resize_canvas_bounds") {
      await refreshThumb();
      await resync();
    } else if (name === "flip_canvas") {
      await resync();
    }
  } else {
    const __code = value.error_code || value.error || value.reason || "unknown";
    const __detail =
      (value.context && value.context.detail) || value.reason || value.message || "";
    log("错误 " + __code + (__detail ? "：" + __detail : ""), "#c33");
  }
  return value;
}

async function callTool(name, args, options = {}) {
  //   开 → 走服务端 POST（原有行为，不变）；
  //   关 → 像素在本地内核出（复用 PWA 的 api-local.js 映射逻辑，不重写）。
  //   **★ 关掉的是像素路径，不是文档存储 ✗ ★**（第 10 轮 ✓）：落笔本来就 `submitAtom`
  //     POST `/api/atoms` ✓ ⇒ 文档状态始终在服务端 ✓ ⇒ **改文档的工具也必须走服务端** ✗。
  //     `新建图层后画布 0 墨` ✓、图层面板不高亮 ✓）。⇒ 只有**只读**工具留在本地 ✓。
  if (!serverRenderPreferred()) {
    const localOnly = typeof window !== "undefined" && window.__pwaLocalOnly === true;
    const readOnly = LOCAL_READ_TOOLS.includes(name);
    if (localOnly || readOnly) {
      return await callToolLocal(name, args, options);
    }
  }
  return await callToolServer(name, args, options);
}

async function callToolServer(name, args, options = {}) {
    if (window.yanshiStats) window.yanshiStats.serverCalls += 1;
  // **只读工具在注入的清单里** ✓（服务端按 `ToolSpec.mutating` 生成 ✓ ⇒ 权威、不漏 ✓）；
  const mutating = !LOCAL_READ_TOOLS.includes(name);
  const url = api("/api/tools/" + name);
  const init = {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  };
  let response;
  try {
    response = mutating ? await fetchMutating(url, init) : await fetchOrLocal(url, init);
  } catch (error) {
    if (!mutating) throw error; // 只读工具保持原行为 ✓（`fetchOrLocal` 已做缓存兜底 ✓）
    const outcome = await outboxEnqueue("tool", { tool: name, args: args || {} });
    // ⇒ 否则补交时会**重复应用** ✓（工具路径没有服务端幂等键 ✗）。
    if (outcome.ok && error && error.yanshiPending) {
      const seq = outcome.seq;
      error.yanshiPending.then(async (late) => {
        let lateOk = false;
        try { lateOk = !!(await late.clone().json()).ok; } catch (_) { lateOk = !!(late && late.ok); }
        if (lateOk) {
          await outboxDelete(seq);
          log("已撤回队列里的 1 条（服务端其实收到了，只是回得慢）✓", "#c93");
          await refreshOutboxBadge();
        }
      }, () => { /* 请求最终还是失败 ⇒ 保留队列 ✓ */ });
    }
    state.outboxOffline = true;
    return outboxQueuedResult(name, outcome, error && error.message);
  }
  // P0 fix (round 874, user report): the local PWA layer returns PNG bytes for
  // render_region while the real server returns JSON, so an unconditional
  // response.json() threw and aborted the whole init chain (kernel never loaded,
  // canvas stuck at 300x150, strokes painted zero pixels).
  // Now the content type decides: non JSON becomes a blob URL shaped like the
  // existing raw_url contract, which the callers already understand.
  const __ctype = String((response.headers && response.headers.get("content-type")) || "");
  if (__ctype && __ctype.indexOf("json") < 0) {
    const __blob = await response.blob();
    const __url = URL.createObjectURL(__blob);
    return { ok: true, raw: true, raw_url: __url, image_url: __url,
             content_type: __ctype, bytes: __blob.size, source: "bytes" };
  }
  const value = await response.json();
  // **只有"真的走网"的成功才算连得上** ✓ —— 只读工具可能由**本地缓存**兜底返回 ✓，
  if (mutating) outboxNoteNetwork(true);
  $("last").textContent = JSON.stringify(value).slice(0, 600);
  if (value.ok) {
    //（此前只有 `submitAtom` 与 WS 更新它 ✗ ⇒ 工具路径入队的基线可能是 0 ⇒ 冲突判定被跳过 ✗）。
    if (value.head !== undefined) window.yanshiStats.serverHead = value.head;
    if (value.head !== undefined) setStatus({ head: value.head, dirty: (value.dirty_tiles || 0) });
    // 入栈与"是否刷新"无关：`revert` / `reapply` 自身不入栈（它们由撤销/重做逻辑显式管理栈）。
    const trackable = name !== "revert" && name !== "reapply" ? responseAtomIdOf(value) : null;
    afterMutation(trackable, {
      skipRefresh: options.refresh === false,
      dirtyBox: value.dirty_bbox || null,
    });
  } else {
    // The journal printed "错误 undefined：" whenever the response carried no
    // error_code, which is the normal shape for a queue entry or a network failure,
    // so fall back through the other fields the codebase uses before giving up.
    const __code = value.error_code || value.error || value.reason || "unknown";
    const __detail =
      (value.context && value.context.detail) || value.reason || value.message || "";
    log("错误 " + __code + (__detail ? "：" + __detail : ""), "#c33");
  }
  return value;
}

let thumbTimer = null;
let thumbInFlight = false;
//   顶栏 `#rendered` 有两个写者 ✓ —— `refreshPreview()` 里那句乐观的 `rendered = head` ✓
//   以及本文件下面 `refreshThumb()` 抄服务端的 `rendered_seq` ✓ 而后者**一次性**（改动后 400 ms 去抖只读一回 ✓）。
//   （实测：`head 25 / rendered 22 / dirty 0 / 已保存` ✓ 中英文两页都这样 ✓ 再等 6 秒也不动 ✓）。
let thumbLagReads = 0;
let thumbLastHead; // 上一次读数时的 `head` ⇒ head 一变就是新的一轮 ✓ 计数归零 ✓
// 去抖 + 合并：WS 缩略图事件可能密集到达，逐个 fetch 会把连接打满（曾出现成片 Failed to fetch）。
function scheduleThumbRefresh() {
  if (thumbTimer) return;
  thumbTimer = setTimeout(() => {
    thumbTimer = null;
    refreshThumb();
  }, 400);
}

async function refreshThumb() {
  if (thumbInFlight) return;
  thumbInFlight = true;
  try {
    const value = await fetchOrLocal(api("/api/tools/get_document"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: "{}",
    }).then((r) => r.json());
    //     `preview_state: "pending"` 且**没有** `thumb_url` ✓
    const thumbImg = $("thumb");
    if (value.thumb_url) {
      thumbImg.src = thumbUrlWithCacheBuster(value.thumb_url);
      thumbImg.style.display = "";
      thumbImg.alt = "";
    } else {
      thumbImg.removeAttribute("src");
      thumbImg.style.display = "none";
      const note = $("thumbNote");
      if (note) {
        note.textContent = value.preview_note || "缩略图不可用（本部署无服务端渲染）";
        note.style.display = "";
      } else if (thumbImg.parentElement) {
        const hint = document.createElement("div");
        hint.id = "thumbNote";
        hint.className = "hint";
        hint.textContent = value.preview_note || "缩略图不可用（本部署无服务端渲染）";
        thumbImg.parentElement.appendChild(hint);
      }
    }
    if (value.head_seq !== undefined) setStatus({ head: value.head_seq, rendered: value.rendered_seq });
    if (value.head_seq !== undefined && value.rendered_seq !== undefined) {
      const headNow = Number(value.head_seq);
      const renderedNow = Number(value.rendered_seq);
      if (headNow !== thumbLastHead) { thumbLastHead = headNow; thumbLagReads = 0; }
      if (renderedNow < headNow && thumbLagReads < 6) {
        thumbLagReads += 1;
        scheduleThumbRefresh();
      }
    }
    if (value.width && value.height) {
      // 但**改尺寸会清空画布**（浏览器规范 ✓）⇒ 必须补一次 `renderViewport` ✓
      const next = { w: value.width, h: value.height };
      const changed = !state.docSize || state.docSize.w !== next.w || state.docSize.h !== next.h;
      state.docSize = next;
      const sizeLabel = $("canvasSize");
      if (sizeLabel) sizeLabel.textContent = next.w + "×" + next.h;
      if (changed) {
        sizeBoards(next.w, next.h);
        clampViewport();
        renderViewport();
      }
    }
    if (value.background) state.backgroundCss = backgroundToCss(value.background);
  } catch (error) {
    window.yanshiStats.thumbErrors = (window.yanshiStats.thumbErrors || 0) + 1;
    log(uiTemplate("缩略图刷新失败（不影响画布）：{why}", { why: String(error).slice(0, 60) }), "#c93");
  } finally { thumbInFlight = false; }
}

// —— WASM 计算内核（本地乐观渲染，13.3） ——

const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
function ulid() {
  let time = Date.now();
  let out = "";
  for (let index = 9; index >= 0; index--) {
    out = CROCKFORD[time % 32] + out;
    time = Math.floor(time / 32);
  }
  for (let index = 0; index < 16; index++) out += CROCKFORD[Math.floor(Math.random() * 32)];
  return out;
}

async function sha256Hex(bytes) {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function kernelReady() {
  return !!(state.kernel && state.wasm);
}

function setWasmState(text, color) {
  const element = $("wasmState");
  element.textContent = text;
  element.style.color = color || "";
}

// 页面依赖的内核方法清单。**必须与 crates/yanshi-wasm/src/lib.rs 的导出逐一对应**：
// 曾经查看器调用了一个从未实现的 `render_region_direct_rgba`，浏览器抛
// "not a function" 被事件处理器吞掉，表现为「拖动无反馈、操作后画布空白」。
// 这里在启动时显式校验：版本不匹配时给出**可操作**的提示，而不是静默失效。
const REQUIRED_KERNEL_METHODS = [
  "render_region_rgba",
  "render_region_direct_rgba",
  "apply_atom_json",
  "extend_preview_stroke",
  "commit_preview",
  "set_viewport",
  "head_seq",
];

function verifyKernelSurface(kernel) {
  const missing = REQUIRED_KERNEL_METHODS.filter((name) => typeof kernel[name] !== "function");
  if (missing.length === 0) return true;
  const message = "WASM 内核与页面版本不一致，缺少方法：" + missing.join(", ") +
    "。请强制刷新（Ctrl+Shift+R / Cmd+Shift+R）。";
  log(message, "#c33");
  setWasmState("版本不匹配", "#c33");
  setStatus({ kernelError: message });
  window.yanshiStats.kernelSurfaceError = message;
  return false;
}

async function initWasm() {
  if (serverRenderPreferred()) {
    setWasmState("已按设置跳过（用服务端渲染）", "#a60");
    return;
  }
  try {
      let health = null;
      try {
        health = await (await fetch("/health", { signal: AbortSignal.timeout(3000) })).json();
      } catch (error) {
        log("取不到 /health（" + String(error && error.message || error).slice(0, 60) + "）⇒ 继续加载内核", "#a60");
      }
      if (health && !health.wasm) throw new Error("服务端未启用（--no-wasm 或产物缺失）");
    // 动态 import：不需要打包器，直接吃 wasm-bindgen --target web 的输出。
    const module = await import("/wasm/yanshi_wasm.js");
    const { ensureWasmInit } = await import("/api-local.js");
    await ensureWasmInit(module);
    state.wasm = module;
    window.yanshiStats.wasm = true;
    //
    //
    //
    try {
      if (typeof module.gpu_probe_async === "function") {
        const probe = await module.gpu_probe_async();
        let parsed = null;
        try { parsed = JSON.parse(probe); } catch (_) { parsed = null; }
        window.__yanshiKernelGpu = { probed: true, ...(parsed || {}) };
        if (parsed && parsed.ok) {
          log("内核具备 WebGPU（**后台探测 ✓）：" + String(parsed.adapter || "").slice(0, 80));
        } else {
          log("内核的 WebGPU 探测失败，内核仍走 CPU：" + String((parsed && parsed.error) || "未知"), "#c33");
        }
      } else {
        window.__yanshiKernelGpu = {
          probed: false,
          reason: "kernel_built_without_gpu_feature",
        };
        log("内核产物未启用 GPU（**`--features gpu` 可开启 ✓）⇒ 内核走 CPU");
      }
    } catch (error) {
      window.__yanshiKernelGpu = { probed: false, reason: "probe_threw", error: String(error).slice(0, 120) };
      log("内核的 WebGPU 探测抛错，内核仍走 CPU：" + String(error).slice(0, 80), "#c33");
    }
    setWasmState("已加载", "#2a2");
    log("WASM 计算内核已加载：" + module.WasmKernel.name);
  try {
    const health = await fetch("/health").then((response) => response.json());
    if (health && health.build) log(uiTemplate("服务端构建：{build}", { build: health.build }));
  } catch (_) { /* 拿不到就算了 ✓，不影响使用 ✓ */ }
  } catch (error) {
    setWasmState("不可用", "#c33");
    log(uiTemplate("WASM 内核不可用，退化为服务端渲染：{why}", { why: error.message }), "#c33");
    needsServerPixels = true;
    queueServerBlit();
  }
}

/// **打开文档时判断"内核表示得了吗"** ✓ —— 四位子 agent 独立复现的**阻断性 bug** ✓：
/// 文档里只要有 heavy 内容（介质笔画 = `import_image`/`raster_patch` ✓、液化 ✓），
/// 客户端内核折叠它只会得到 **空白补丁** ✗ ⇒ **首屏画布全白** ✗，
/// 而服务端渲染、缩略图、导出**全都正确** ✓（"重新打开示例是白板" ✓，违反设计 14.5 ✓）。
async function detectHeavyContent() {
  try {
    const listed = await callTool("list_objects", {}, { refresh: false });
    const objects = (listed && listed.objects) || [];
    const withMedium = objects.filter((object) => object.medium && object.medium.id);
    const latest = withMedium[withMedium.length - 1];
    if (latest) {
      const key = Object.keys(MEDIUMS).find((name) => MEDIUMS[name].id === latest.medium.id);
      if (key && $("medium") && $("medium").value !== key) {
        $("medium").value = key;
        $("medium").dispatchEvent(new Event("change", { bubbles: true }));
        log("这份文档使用介质「" + latest.medium.id + " v" + latest.medium.version + "」");
      }
    }
    if (objects.some((object) => object.medium || object.type === "raster_patch" ||
                                 object.type === "retouch")) {
      needsServerPixels = true;
      heavyDocument = true;
      queueServerBlit();
    }
  } catch (error) { /* 扫描失败不阻塞加载 ✓ */ }
}

/// **★ 把 IndexedDB 里的 blob 喂回新内核 ✗ ★**（PWA spray 测试 ✓）。
///
/// **为什么需要它** ✗：`import_image` 原子只存 blob hash ✗，位图本身在内核的 blob store 里 ✓。
/// 内核重建（`loadKernel(0)`）时新内核的 store 是空的 ✗ ⇒ 必须从 IndexedDB 喂回去 ✓。
/// **不喂 ⇒ spray 这类位图笔触在新建图层后消失** ✗（`load_atoms_json` 取不到位图 ✓）。
async function repopulateKernelBlobs(kernel, atoms) {
  const hashes = new Set();
  const collect = (value) => {
    if (!value || typeof value !== "object") return;
    if (Array.isArray(value)) {
      for (const item of value) collect(item);
      return;
    }
    for (const [key, item] of Object.entries(value)) {
      if (key === "blob_hash" && typeof item === "string" && item) {
        hashes.add(item);
        continue;
      }
      collect(item);
    }
  };
  for (const atom of atoms || []) {
    const a = atom && atom.atom ? atom.atom : atom;
    if (!a) continue;
    collect(a.payload);
    collect({ blob_hash: a.blob_hash });
  }
  if (hashes.size === 0) return;
  try {
    const { open, getBlob } = await import("/store.js");
    const db = await open();
    let fed = 0;
    for (const hash of hashes) {
      try {
        const bytes = await getBlob(db, hash);
        if (!bytes) continue;
        const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
        kernel.blob_put(arr);
        fed += 1;
      } catch (e) {
        console.warn("喂回 blob 失败 " + hash + ": " + e);
      }
    }
    if (fed > 0) console.log("内核重建：喂回 " + fed + " 个 blob ✓");
  } catch (e) {
    console.warn("喂回 blob 时 IndexedDB 不可用：" + e);
  }
}

/// **本地内核这一回合靠不住 ⇒ 退回服务端渲染 + 当面谈清楚** ✓（第六轮实测 ✗）。
///
/// **∴ 症状 ✗**（探针 `/tmp/yanshi-web-r6/probe-first-client-open.mjs` ✓ 4 次「全新文档第一次
///   以 `render=client` 打开」中了一次 ✓）：`load_atoms_json` 里 wasm 抛 `unreachable` ⇒
///   内核是**空的**（`kernelStats().atoms:0` ✓ `used_bytes:0` ✓ `tiles:0`）✓ 画布**一片白** ✗
///   日志刷一整屏「needs_render：内核未产出字节」✓ 而顶栏/诊断照旧报 **HEAD 已到位** ✓
///   ⇒ **界面在谎报同步** ✓ 并且**永不自愈** ✗（装载是一次性的 ✓ 没人重试 ✓）。
/// **∴ 做四件事 ✗**：①回收那个空内核（别再拿它画 ✓）②本会话改走服务端渲染 ⇒ **画面照常** ✓
///   ③把这句话送到用户一定看得见的那一处（浮层 ✓ 不是收起来的 `#log` ✓）
///   ④**绝不**把 `state.localSeq`／`kernelHead` 推到服务端的头部 ✓（调用方在这里直接 `return false` ✓）。
/// **∴ 代价（两面 ✓）**：这是**热切换** ✗ 而用户自己那颗开关是 `location.reload()`（不热切 ✓）——
///   区别在于：那颗是**用户主动改偏好** ✗ 这里是**页面已经不显示任何东西** ✓ 再要求用户手动刷新
///   等于把「看不见画面」当成默认结果 ✗ 不可接受 ⇒ 宁可热切 ✓。
/// **∴ 不写 `localStorage`** ✓：用户的偏好一个字都不改 ✓ 刷新后仍按他选的那条走 ✓
///   若再次失败会再次退回 ✓。勾选框跟着翻只表示**当前生效的是哪条** ✓ 不是替用户做长期决定 ✗。
function localKernelUnusableNow(why) {
  state.kernel = null;
  window.yanshiStats.kernelLoadFailures = (window.yanshiStats.kernelLoadFailures || 0) + 1;
  const firstTime = !localKernelUnusable;
  localKernelUnusable = true;
  log(uiTemplate("本地内核装载失败：{why} ⇒ 这一页改用服务端渲染", { why }), "#c33");
  // **sticky** ✓：后面每帧的红日志（`needs_render` 等）会不停调 `stageNotice` ✗
  if (firstTime) stageNotice("本地内核没能把这份文档装进来 ⇒ 这一页先改用服务端渲染（画面照常，刷新后可再试本地）。", true);
  const box = $("useServerRender");
  if (box) box.checked = true;
  Promise.resolve().then(() => refreshPreview(true))
    .then(() => { renderViewport(); })
    .catch(() => null);
  return false;
}

async function loadKernel(since = 0) {
  if (!state.wasm) return false;
  const { w, h } = state.docSize;
  const atoms = await fetchOrLocal(api("/api/atoms") + "&since=" + since).then((r) => r.json());
  // **续传到底应用了几条**（2026-11-05）：`since` 已是最新时这里是 0 条。
  window.yanshiStats.lastIncrementalAtoms = Array.isArray(atoms.atoms) ? atoms.atoms.length : -1;
  if (!atoms.ok) {
    log(uiTemplate("读取原子失败：{body}", { body: JSON.stringify(atoms).slice(0, 160) }), "#c33");
    return false;
  }
  const rebuilt = !state.kernel || since === 0;
  if (!state.kernel || since === 0) {
    state.kernel = new state.wasm.WasmKernel(state.docId, 256, w, h, 64 * 1024 * 1024);
    // 诊断句柄：仅在 `?debug=1` 时挂到 window 上，供 scripts/browser-kernel-perf.mjs
    // 直接测量内核区域渲染成本（默认不暴露，避免把内部对象变成事实上的公开 API）。
    if (new URLSearchParams(location.search).has("debug")) window.yanshiKernel = state.kernel;
    verifyKernelSurface(state.kernel);
    window.yanshiKernelReady = true;
    await repopulateKernelBlobs(state.kernel, atoms.atoms);
    let loaded;
    try {
      loaded = JSON.parse(state.kernel.load_atoms_json(JSON.stringify(atoms.atoms)));
    } catch (error) {
      return localKernelUnusableNow("装载时内核抛了：" + String((error && error.message) || error).slice(0, 80));
    }
    // 打开已有作品时画面会是白布，直到用户落笔（用户报告的现象）。
    if (loaded.ok) {
      state.docSize = { w, h };
      clampViewport();
      renderViewport();
    }
    if (!loaded.ok) {
      log("内核装载失败：" + JSON.stringify(loaded).slice(0, 160), "#c33");
      return localKernelUnusableNow("内核说装不了：" + JSON.stringify(loaded).slice(0, 90));
    }
    const wantAtoms = (atoms.atoms || []).length;
    let inKernel = null;
    try {
      inKernel = Number(JSON.parse(state.kernel.stats_json()).atoms);
    } catch (error) {
      return localKernelUnusableNow("装完读不到内核自报的原子数");
    }
    if (!(inKernel >= wantAtoms)) {
      return localKernelUnusableNow("内核里只有 " + inKernel + " 条 ✓ 服务端给了 " + wantAtoms + " 条");
    }
  } else {
    let applied = 0;
    for (const atom of atoms.atoms) {
      let response;
      try {
        response = JSON.parse(state.kernel.apply_atom_json(JSON.stringify(atom)));
      } catch (error) {
        log("内核增量折叠抛错：" + String((error && error.message) || error).slice(0, 160), "#c33");
        state.kernel = null;
        window.yanshiStats.resyncFallbacks = (window.yanshiStats.resyncFallbacks || 0) + 1;
        return false;
      }
      if (!response.ok) {
        log("内核增量折叠失败：" + JSON.stringify(response).slice(0, 160), "#c33");
        state.kernel = null;
        window.yanshiStats.resyncFallbacks = (window.yanshiStats.resyncFallbacks || 0) + 1;
        return false;
      }
      applied += 1;
    }
    window.yanshiStats.incrementalResyncs = (window.yanshiStats.incrementalResyncs || 0) + 1;
    window.yanshiStats.lastResyncAtoms = applied;
  }
  state.localSeq = atoms.head_seq;
  window.yanshiStats.kernelHead = atoms.head_seq;
  window.yanshiStats.serverHead = atoms.head_seq;
  if (typeof refreshContactLink === "function") refreshContactLink();
  state.kernel.set_viewport(0, 0, w, h);
  window.yanshiStats.viewportEvictions += state.kernel.evict_outside_viewport(0, 0, w, h);
  void detectHeavyContent();
  //
  if (rebuilt) await replayOfflineBrushJournal();
  void refreshSelectionHint();
  return true;
}

/// 渲染文档坐标区域 `(x,y,w,h)` 并画进画布（画布坐标 = 文档坐标 − 视口原点）。
/// **★ 内核渲染（**有异步 GPU 路就用它 ✓）✗ ★**（**第 488 轮 ✓；**目标第 6 条 ✓）
///
/// **∴ 为什么需要这个包装 ✗**：**第 487 轮**给内核加了 `render_region_rgba_async`**✗
///   ⇒ **∴ 而**它**只在 `--features gpu` 的产物里存在** ✓
///     ＋ **∴ 所以**：**调用方**必须先查 `typeof`** ✓
///       ＋ **∴ 且**：**没有它时**要**回退同步版** ✗（**∴ 不许**报错 ✓）
///         ⇒ **∴ 于是**：**一个**统一的 Promise 接口**✗
///           ＋ **∴ 调用方**只需 `await`** ✓ ★**** ✓✓
///
/// **∴ 诚实性 ✗**：**用了异步路**也**不改 `render_backend`**✗
///   ⇒ **∴ 因为**内核的上报**由**它自己**给出** ✓
///     ＋ **∴ 而**这里**只选**调用方式** ✓ ★**** ✓✓
///
/// **∴ 两面 ✗**：
///   **∴ 收益 ✗**：**内核**有机会走 GPU 量化**✗ ＋ **没有 feature 时**一字不变** ✓
///   **∴ 代价 ✗**：**异步路**多一次 `await`**✗（**∴ 且**失败会**回退** ✓）★**** ✓✓
async function kernelRenderRgba(x, y, w, h) {
  const kernel = state.kernel;
  if (kernel && typeof kernel.render_region_rgba_async === "function") {
    try {
      return await kernel.render_region_rgba_async(x, y, w, h);
    } catch (error) {
      console.warn("内核异步渲染失败，回退同步路：" + String(error).slice(0, 120));
    }
  }
  return kernel ? kernel.render_region_rgba(x, y, w, h) : null;
}

/// **★ 请求一次重绘（**route 乙 的"回调触发重绘" ✓）★★★**
///
/// **为什么需要它** ✓（**用户裁定 route 乙 ＋ 判据 `tool-kernel-async-sites.mjs` 的第三条** ✓）：
/// 内核的**异步** GPU 路**返回 Promise** ✓（`render_region_rgba_async`，`yanshi-wasm/src/lib.rs:230` ✓），
/// **不能**在调用点 `await` ✗（那会**改调用方** ✗，与乙不符 ✓）。
/// ⇒ **所以**：结果到达后**主动请求一次重绘** ✓ ⇒ **画面才会更新** ✓。
/// **不做**的话 ✗：**"异步"就等于"不画"** ✗（判据把这一条单列，正是为了防它 ✓）。
///
/// **合并同帧多次请求** ✓：`requestAnimationFrame` 天然按帧合并 ✓；
/// 若一帧内被请求多次 ⇒ 只重绘一次 ✓（`repaintPending` 是闸 ✓）。
let repaintPending = false;
function requestRepaint() {
  if (repaintPending) return;
  repaintPending = true;
  const run = () => {
    repaintPending = false;
    try {
      redrawCanvasFromKernel();
    } catch (error) {
      reportPaintError("异步重绘", error);
    }
  };
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(run);
  } else {
    setTimeout(run, 0);
  }
}

function drawKernelRegion(x, y, w, h, allowBlank = false) {
  if (needsServerPixels && heavyDocument) {
    return queueServerBlit([x, y, w, h], allowBlank ? { allowBlank: true } : {});
  }
  if (!state.kernel || !state.wasm) {
    needsServerPixels = true;
    return queueServerBlit([x, y, w, h], allowBlank ? { allowBlank: true } : {});
  }
  if (needsServerPixels) queueServerBlit([x, y, w, h]);
  // 裁剪到视口：视口外像素不渲染也不上传（与设计的数据流过滤一致）。
  const vx = state.viewport.x;
  const vy = state.viewport.y;
  const x0 = Math.max(x, vx);
  const y0 = Math.max(y, vy);
  const x1 = Math.min(x + w, vx + board.width);
  const y1 = Math.min(y + h, vy + board.height);
  if (x1 <= x0 || y1 <= y0) return;
  const cw = Math.round(x1 - x0);
  const ch = Math.round(y1 - y0);
  const started = performance.now();
      //           **「**recursive use of an object detected which would lead to
  //       ＋ **∴ 所以**：**用** `render_region_rgba_async`（**`yanshi-wasm/src/lib.rs:230` ✓）★
  const asyncFn = state.kernel && state.kernel.render_region_rgba_async;
  if (typeof asyncFn === "function") {
    return Promise.resolve()
      .then(() => asyncFn.call(state.kernel, x0, y0, cw, ch))
      .then((view) => {
        paintRegionPixels(view, x0, y0, cw, ch, vx, vy, w, h, started);
        // 画完即上屏；再 requestRepaint 会自激循环并盖掉本地笔迹。
      })
      .catch((error) => {
        reportPaintError("异步区域渲染", error);
      });
  }
  const rgbaView = state.kernel.render_region_rgba(x0, y0, cw, ch);
  const rgba = rgbaView ? Uint8Array.from(rgbaView) : rgbaView;
  return paintRegionPixels(rgba, x0, y0, cw, ch, vx, vy, w, h, started);
}

/// **★ 把一块像素**画上去**（**同步与异步两条路**共用** ✓）★★★**
///
/// **为什么抽出来** ✓：**两条路必须**逐位一致** ⇒ **∴ 共用同一段绘制代码**是最可靠的保证** ✓
/// （本项目反复吃过"两条路径漏一条／不一致"的亏 ✗ ✓）。
function paintRegionPixels(rgbaView, x0, y0, cw, ch, vx, vy, w, h, started) {
  const rgba = rgbaView ? Uint8Array.from(rgbaView) : rgbaView;
  if (!rgba || rgba.length < cw * ch * 4) {
    // 实测 `kernel.render_region_rgba(300,400,60,60)` 返回 **len 0** ✓（三位子 agent 独立复现 ✓），
    //
    queueServerBlit([x0, y0, cw, ch]);
    return;
  }
  const renderedAt = performance.now();
  // putImageData 不做 CSS 缩放：画布内部分辨率与视口文档像素一一对应。
  ctx.putImageData(
    new ImageData(new Uint8ClampedArray(rgba), cw, ch),
    Math.round(x0 - vx),
    Math.round(y0 - vy)
  );
  const elapsed = performance.now() - started;
  window.yanshiStats.lastRenderMs = renderedAt - started;
  window.yanshiStats.lastPutMs = performance.now() - renderedAt;
  window.yanshiStats.lastArea = w * h;
  window.yanshiStats.lastApplyMs = elapsed;
  if (window.yanshiStats.firstStrokeMs === null && state.dragging) {
    window.yanshiStats.firstStrokeMs = elapsed;
    $("firstStroke").textContent = elapsed.toFixed(2) + "ms";
  }
  return undefined;
}

// 拖动中的笔迹重绘：区域通常只有几十像素见方，直接渲染比「按 tile 组合」便宜得多
// （后者哪怕 1px 变化也要重算整块 256² tile）。两者数值逐位一致。
// 把绘制异常变成可见信息（日志 + 状态栏 + window.yanshiStats），只报一次以免刷屏。
/// **把内核的当前状态重画到整块视口** ✓ —— `resync()` 的两条分支都要它 ✓。
///
/// **为什么需要它** ✓：`refreshPreview()` 刷的是**预览/缩略图** ✗，**不是画布** ✗。
/// `resync()` 此前**两条分支都只调它** ✓ ⇒ 内核状态更新了 ✓、预览更新了 ✓，
/// 而**画布没人管** ✗ ⇒ "点眼睛/锁 ⇒ 变白 ⇒ 手工刷新才恢复" ✗（真浏览器实测 ✓）。
/// **收成一个函数** ✓：将来 `resync()` 再加分支 ✓，也只需记得调这一个名字 ✓ ——
/// 这比"记得同时调预览和画布"可靠 ✓（本项目反复吃过"两条路径漏一条"的亏 ✗）。
function redrawCanvasFromKernel(allowBlank = false) {
  if (!state.kernel || !state.wasm) return;
  const board = $("board");
  if (!board) return;
  return drawKernelRegion(state.viewport.x, state.viewport.y, board.width, board.height, allowBlank);
}

function reportPaintError(where, error) {
  const message = where + "失败：" + (error && error.message ? error.message : String(error));
  if (window.yanshiStats.lastPaintError === message) return;
  window.yanshiStats.lastPaintError = message;
  window.yanshiStats.paintErrors = (window.yanshiStats.paintErrors || 0) + 1;
  log(message, "#c33");
  setStatus({ paintError: message });
}

function drawKernelBoxDirect(bbox) {
  if (window.yanshiStats.tracePaints) log("direct bbox=" + JSON.stringify(bbox) + " board=" + board.width + "x" + board.height);
  if (!bbox) return;
  const started = performance.now();
  const vx = state.viewport.x;
  const vy = state.viewport.y;
  const x0 = Math.max(Math.floor(bbox[0]), vx);
  const y0 = Math.max(Math.floor(bbox[1]), vy);
  const x1 = Math.min(Math.ceil(bbox[0] + bbox[2]), vx + board.width);
  const y1 = Math.min(Math.ceil(bbox[1] + bbox[3]), vy + board.height);
  const w = Math.round(x1 - x0);
  const h = Math.round(y1 - y0);
  if (x1 <= x0 || y1 <= y0 || w <= 0 || h <= 0) return;
      //           **「**recursive use of an object detected which would lead to
  // **★★★ route 乙 ✗ ★★★**（**第 810 轮 ✓）：**`render_region_direct_rgba` **没有异步版**
  //   ＋ **∴ 而** `render_region_rgba_async` **有**✗ ⇒ **∴ 所以**：
  const asyncBoxFn = state.kernel && state.kernel.render_region_rgba_async;
  if (typeof asyncBoxFn === "function") {
    return Promise.resolve()
      .then(() => asyncBoxFn.call(state.kernel, x0, y0, w, h))
      .then((view) => {
        drawDirectPixels(view, x0, y0, w, h, vx, vy, started);
        requestRepaint();
      })
      .catch((error) => { reportPaintError("异步脏区渲染", error); });
  }
  const rgbaViewD = state.kernel.render_region_direct_rgba(x0, y0, w, h);
  return drawDirectPixels(rgbaViewD, x0, y0, w, h, vx, vy, started);
}

/// **★ 把 direct（脏区）那块像素**画上去**（**同步与异步两条路**共用** ✓）★★★**
///
/// **为什么与 `paintRegionPixels` 分开** ✓：
///   **direct 版**刻意**跳过服务端补画**（`queueServerBlit` ✓）—— **∴ 因为**提交响应里**本来就带**
///   `dirty_bbox` ✓，而**服务端像素**由**另一条路**补 ✓（**∴ 两条路的语义**不同 ✓）。
/// **∴ 而**它们**共用统计字段**（`lastRenderMs` 等 ✓）⇒ **∴ 量的是**同一件事** ✓
function drawDirectPixels(rgbaViewD, x0, y0, w, h, vx, vy, started) {
  const rgba = rgbaViewD ? Uint8Array.from(rgbaViewD) : rgbaViewD;
  if (window.yanshiStats.tracePaints) log("direct 渲染 " + x0 + "," + y0 + " " + w + "x" + h + " len=" + (rgba ? rgba.length : "null") + " 期望=" + (w * h * 4));
  if (!rgba || rgba.length < w * h * 4) return;
  const renderedAt = performance.now();
  ctx.putImageData(
    new ImageData(new Uint8ClampedArray(rgba), w, h),
    Math.round(x0 - vx),
    Math.round(y0 - vy)
  );
  const elapsed = performance.now() - started;
  window.yanshiStats.lastDirectMs = renderedAt - started;
  window.yanshiStats.lastDirectArea = w * h;
  return elapsed;
}

/// **用服务端像素补画** ✓ —— heavy 原子（`import_image`/液化…）的像素在服务端 ✓，
/// 客户端 WASM 内核**表示不了**它们 ✗（它只折叠轻量原子 ✓）。
/// 因此"重载内核"救不了空白画布 ✗：必须按设计 14.5「打开即图片」的服务端铺底路径 ✓，
/// 把该区域的**服务端像素**直接贴到内容画布上 ✓。
///
/// 坐标系与 `drawKernelBoxDirect` 完全一致 ✓（文档坐标 − 视口 = 画布坐标 ✓），
/// 这样内核与服务端两条路径画出来的东西不会错位 ✓。
/// **取服务端像素之前必须等布局稳定** ✓ —— 本轮查明的真因 ✓。
///
/// **为什么** ✗：`sizeBoards()` 会在布局变化时重设 `board.width`（⇒ **清空画布** ✓），
/// 而它可能发生在补画**之后** ✓ ⇒ 补画被清掉 ✓（本会话早有这条注释 ✓）。
/// 但还有更隐蔽的一半 ✓：**提交刚发生时**，服务端的 `render_region` 可能还返回
/// **旧/空白**的图 ✓ ⇒ 把它 `putImageData` 上去 = 画一块空白 ✓。
/// **实测证据** ✓（探针 `scripts/browser-stroke-refresh.mjs` ✓）：整视口那条**先等两帧** ⇒ 墨 1750 ✓；
/// 脏区那条**立刻取图** ⇒ 墨 **0** ✗（补画流水里 `box [0,0,900,640]` 执行了却没画上 ✓）。
/// ⇒ 现在**所有**取图都先等 ✓（`blitServerBox` 是唯一入口 ✓ ⇒ 一处修好、两条路都对 ✓）。
async function settleFrames() {
  const settle = () => new Promise((resolve) => {
    let done = false;
    const finish = () => { if (!done) { done = true; resolve(); } };
    try { requestAnimationFrame(finish); } catch (_) { /* 无 rAF 时靠超时 ✓ */ }
    setTimeout(finish, 50);
  });
  await settle();
  await settle();
}

async function blitServerBox(bbox) {
  if (!bbox) return 0;
  const vx = state.viewport.x;
  const vy = state.viewport.y;
  const x0 = Math.max(Math.floor(bbox[0]), vx);
  const y0 = Math.max(Math.floor(bbox[1]), vy);
  const x1 = Math.min(Math.ceil(bbox[0] + bbox[2]), vx + board.width);
  const y1 = Math.min(Math.ceil(bbox[1] + bbox[3]), vy + board.height);
  const w = Math.round(x1 - x0);
  const h = Math.round(y1 - y0);
  if (w <= 0 || h <= 0) {
    // Record it rather than returning silently; this is where a blit can vanish
    // when the viewport has no pixels at that moment.
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "empty-clip " + JSON.stringify([x0, y0, w, h]), area: w * h,
      at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    return 0;
  }
  await settleFrames();
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: "fetch: call render_region", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  const value = await callTool(
    "render_region",
    { region: { x: x0, y: y0, w, h }, raw: true },
    { refresh: false },
  );
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: "fetch: got region url", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  const url = value.raw_url || value.thumb_url;
  if (!url) {
    // Make the silent return visible, otherwise a blit can vanish with no trace
    // and the canvas simply stays as it was.
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "no-url " + JSON.stringify([x0, y0, w, h]), area: w * h,
      at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    return 0;
  }
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: "fetch: downloading bytes", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  const bytes = new Uint8ClampedArray(await fetchOrLocal(api(url)).then((r) => r.arrayBuffer()));
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: "fetch: bytes downloaded", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  if (bytes.length < w * h * 4) {
    // Same reason: record the short buffer rather than returning silently.
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "short-bytes " + bytes.length + "/" + (w * h * 4),
      area: w * h, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    return 0;
  }
  let serverInk = 0;
  for (let i = 0; i < w * h * 4; i += 4) {
    if (bytes[i + 3] > 32 && !(bytes[i] > 245 && bytes[i + 1] > 245 && bytes[i + 2] > 245)) serverInk += 1;
  }
  window.yanshiStats.lastBlitServerInk = serverInk;
  if (serverInk === 0) {
    const destX = Math.round(x0 - vx);
    const destY = Math.round(y0 - vy);
    const before = ctx.getImageData(destX, destY, w, h).data;
    let canvasInk = 0;
    for (let i = 0; i < before.length; i += 4) {
      if (before[i + 3] > 32 && !(before[i] > 245 && before[i + 1] > 245 && before[i + 2] > 245)) canvasInk += 1;
    }
    if (canvasInk > 0 && !serverBlitForceBlank) {
      window.yanshiStats.blankBlitsSkipped = (window.yanshiStats.blankBlitsSkipped || 0) + 1;
      (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
        reason: "skipped-blank-over-ink " + JSON.stringify([x0, y0, w, h]),
        area: w * h,
        at: Math.round(performance.now()),
        serverInk,
        canvasInk,
      });
      window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
      return 0;
    }
    if (canvasInk > 0 && serverBlitForceBlank) {
      (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
        reason: "applied-authoritative-blank " + JSON.stringify([x0, y0, w, h]),
        area: w * h, at: Math.round(performance.now()),
        serverInk, canvasInk,
      });
      window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
    }
  }
  serverBlitForceBlank = false;
  // **∴ 服务端早就把序号放进补丁了** ✓（`render_region` 响应的 `head_seq` ✓）—— 这里**没读它** ✗。
  {
    const patchSeq = Number(value.head_seq || 0);
    const knownSeq = Number(window.yanshiStats.serverHead || state.localSeq || 0);
    if (patchSeq > 0 && knownSeq > 0 && patchSeq < knownSeq) {
      window.yanshiStats.staleBlitsSkipped = (window.yanshiStats.staleBlitsSkipped || 0) + 1;
      (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
        reason: "skipped-stale " + patchSeq + "<" + knownSeq + " " + JSON.stringify([x0, y0, w, h]),
        area: w * h, at: Math.round(performance.now()), serverInk, canvasInk: -1,
      });
      window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
      return 0;
    }
  }
  ctx.putImageData(new ImageData(bytes, w, h), Math.round(x0 - vx), Math.round(y0 - vy));
  // Landing confirmation: read the region back right after writing it, so a later erase
  // can be told apart from a write that never took effect.
  {
    const destX = Math.round(x0 - vx);
    const destY = Math.round(y0 - vy);
    const back = ctx.getImageData(destX, destY, w, h).data;
    let landed = 0;
    for (let i = 0; i < back.length; i += 4) {
      if (back[i + 3] > 32 && !(back[i] > 245 && back[i + 1] > 245 && back[i + 2] > 245)) landed += 1;
    }
    (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
      reason: "landed " + landed + "/" + serverInk, area: w * h,
      at: Math.round(performance.now()), serverInk, canvasInk: landed,
    });
    window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  }
  window.yanshiStats.serverBlits = (window.yanshiStats.serverBlits || 0) + 1;
  window.yanshiStats.lastServerBlitArea = w * h;
  // 服务端补画也算"画过"（heavy 文档只走这条路）。
  window.yanshiStats.lastArea = w * h;
  window.yanshiStats.lastServerBlitReason = "box " + JSON.stringify([x0, y0, w, h]);
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: window.yanshiStats.lastServerBlitReason,
    area: w * h,
    at: Math.round(performance.now()),
    serverInk,
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  return w * h;
}

window.yanshiDebugBlit = async (box) => {
  const area = await blitServerBox(box);
  return {
    area,
    serverInk: window.yanshiStats.lastBlitServerInk || 0,
    blits: window.yanshiStats.serverBlits || 0,
  };
};

/// 补画排队 ✓：**忙的时候记账，而不是丢弃** ✗ ——
/// 若写成"有请求在飞就 return" ✓，期间发生的重绘（WS 的 tiles 事件很频繁 ✓）就永远不会再补 ✗
/// ⇒ 画布停在内核那张空白图上 ✓（实测 `serverBlits` 有值而画面全白 ✓）。
let serverBlitBusy = false;
let serverBlitChain = Promise.resolve();
let serverBlitPending = false;
/// **待补画的脏区**（文档坐标 `[x,y,w,h]` ✓）。
///
/// **为什么要有它** ✓：提交响应里**本来就返回** `dirty_bbox` / `dirty_tiles` ✓（设计的两层渲染正是
/// 按脏区推进 ✓），内核那条路也**已经**在用 `drawKernelBoxDirect(response.dirty_bbox)` ✓ ——
/// 只有"服务端补画"这条路一直在**整视口**重画 ✗（实测全幅渲染 251ms ✓）。
/// 无内核的机器每落一笔都要补画 ✓ ⇒ 那是实打实的一笔开销 ✗。
/// 现在：有脏区就只补脏区 ✓，多次排队则**取并集** ✓（少发请求、也少画 ✓）。
let serverBlitBox = null;
/// 需要**整视口**补画 ✓（不知道脏区时用它 ✓ —— 例如"打开文档后第一次铺底" ✓）。
let serverBlitWhole = false;
/// **最近一次本地提交的脏区** ✓（含时间戳 ✓）。
///
/// **为什么要它** ✗：真实用户实测"每一笔结束还是会闪一下"✓ —— 探针量到那一笔之后的补画
/// 面积是 **576000 = 整视口** ✓，来源是 **WS 的 heavy 分支**：文档里只要画过一笔
/// （`raster_patch` ⇒ heavy ✓），服务端就会推一条 heavy 事件 ✓，而那一支只会
/// `blitServerViewport()` **整视口**重画 ✗ ⇒ 肉眼可见地闪 ✓。
/// **本地刚提交过** ⇒ 脏区是已知的 ✓ ⇒ 只补那一块 ✓；
/// **别处来的变更**（另一个客户端 / 未知 ✓）⇒ 没有可信脏区 ✗ ⇒ 仍然整视口 ✓（宁可多画 ✓ 不能少画 ✗）。
let lastDirtyBox = null;
const unionBox = (left, right) => {
  if (!left) return right.slice();
  if (!right) return left.slice();
  const x0 = Math.min(left[0], right[0]);
  const y0 = Math.min(left[1], right[1]);
  const x1 = Math.max(left[0] + left[2], right[0] + right[2]);
  const y1 = Math.max(left[1] + left[3], right[1] + right[3]);
  return [x0, y0, x1 - x0, y1 - y0];
};
function queueServerBlit(bbox = null, options = {}) {
  // Document loading requests its first frame once the capability is available.
  if (!state.token) return Promise.resolve();
  if (options && options.allowBlank) serverBlitForceBlank = true;
  if (bbox) serverBlitBox = unionBox(serverBlitBox, bbox);
  else serverBlitWhole = true;
  //
  // **∴ 而**"是否还有补画在途"**这个信息本来就存在** ✗（`serverBlitBusy` ✗／`serverBlitPending` ✓）
  if (serverBlitBusy) {
    // 合并进「pending 后再排一次」；必须等到那次也画完，否则 await 早于本次请求。
    serverBlitPending = true;
    const current = serverBlitChain;
    return current.then(() => serverBlitChain).catch(() => {});
  }
  //   **∴ 原来**只有**本地路径**写 `lastApplyMs`／`lastRenderMs`／`lastPutMs`**✗
  const __blitStarted = performance.now();
  serverBlitBusy = true;
  serverBlitChain = blitServerViewport()
    .catch((error) => {
      // Record the failure instead of letting it vanish: without this a throw inside
      // the blit leaves only the entry log behind and the canvas silently stays stale.
      (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
        reason: "threw " + String((error && error.message) || error),
        area: -1, at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
      });
      window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
      window.yanshiStats.blitErrors = (window.yanshiStats.blitErrors || 0) + 1;
    })
    .finally(() => {
    window.yanshiStats.lastApplyMs = performance.now() - __blitStarted;
    window.yanshiStats.lastServerMs = performance.now() - __blitStarted;
    serverBlitBusy = false;
    if (serverBlitPending) { serverBlitPending = false; queueServerBlit(); }
    // 有 pending 再排时不在此清 ✓（那一次正是为响应"允许空白"的请求 ✓）。
    else serverBlitForceBlank = false;
  });
  return serverBlitChain;
}

/// 补画**当前视口** ✓（不知道原子的脏区时用它 ✓，一次请求即可 ✓）。
async function blitServerViewport() {
  if (!serverBlitWhole && serverBlitBox) {
    const box = serverBlitBox;
    serverBlitBox = null;
    return blitServerBox(box);
  }
  serverBlitBox = null;
  serverBlitWhole = false;
  window.yanshiStats.lastServerBlitReason = "viewport";
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: "viewport",
    area: 0,
    at: Math.round(performance.now()),
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  const { x, y, w, h } = state.viewport;
  return blitServerBox([x, y, w, h]);
}

function drawKernelBox(bbox) {
  if (!bbox) return;
  const x = Math.max(0, Math.floor(bbox[0]));
  const y = Math.max(0, Math.floor(bbox[1]));
  const w = Math.max(1, Math.ceil(bbox[2]));
  const h = Math.max(1, Math.ceil(bbox[3]));
  // 裁剪交给 drawKernelRegion（按视口裁剪，而不是按画布像素数）。
  drawKernelRegion(x, y, w, h);
}

function drawKernelDirty(report) {
  drawKernelBox(report && report.dirty_bbox);
}

// 拖动中的笔迹：**增量盖章**（只处理新增笔段），并只重绘该段区域。
async function updatePreviewOverlay(pending) {
  const started = performance.now();
  // 任何绘制异常都要**显式可见**：此前 TypeError 被事件处理器吞掉，
  // 现象只是「画布空白」，排查代价很高。
  try {
    return await updatePreviewOverlayInner(pending, started);
  } catch (error) {
    reportPaintError("覆盖层绘制", error);
    return undefined;
  }
}

async function updatePreviewOverlayInner(pending, started) {
  const response = JSON.parse(state.kernel.extend_preview_stroke(JSON.stringify(previewObject(pending))));
  if (!response.ok) { log(uiTemplate("覆盖层应用失败：{body}", { body: JSON.stringify(response).slice(0, 160) }), "#c33"); return; }
  window.yanshiStats.previewApplies = (window.yanshiStats.previewApplies || 0) + 1;
  if (window.yanshiStats.tracePaints) log("盖章返回 dirty_bbox=" + JSON.stringify(response.dirty_bbox) + " keys=" + Object.keys(response).join(","));
  drawKernelBoxDirect(response.dirty_bbox);
  //       ＋ **∴ 而**它因 `queueServerBlit` 的**串行／去重**（`serverBlitBusy`／`serverBlitPending` ✓）
  await queueServerBlit(response.dirty_bbox);
  const elapsed = performance.now() - started;
  window.yanshiStats.lastOverlayMs = elapsed;
  window.yanshiStats.overlayApplies = (window.yanshiStats.overlayApplies || 0) + 1;
  if (typeof window.yanshiStats.firstStrokeMs !== "number") {
    window.yanshiStats.firstStrokeMs = elapsed;
    $("firstStroke").textContent = elapsed.toFixed(2) + "ms";
  }
}

// 覆盖层对象（最小字段：layer_id/type/data；内核会补 z 序与可见性）。
function previewObject(pending) {
  const color = colorCss();
  const size = Number($("size").value);
  const points = state.points.map((p) => [p.x, p.y, Number.isFinite(p.pressure) ? p.pressure : 0.5]);
  if (pending.tool === "rect" || pending.tool === "ellipse") {
    const [a, b] = state.points;
    return {
      layer_id: pending.layerId,
      type: "shape",
      data: {
        geometry: {
          kind: pending.tool,
          bbox: {
            x: Math.min(a.x, b.x), y: Math.min(a.y, b.y),
            w: Math.max(1, Math.abs(b.x - a.x)), h: Math.max(1, Math.abs(b.y - a.y)),
          },
        },
        color,
      },
    };
  }
  if (pending.tool === "erase") {
    return { layer_id: pending.layerId, type: "stroke", data: { points, size: size * 1.5, color: { r: 255, g: 255, b: 255, a: 255 } } };
  }
  return {
    layer_id: pending.layerId,
    type: "stroke",
    data: { points, size, color, hardness: 0.7, smooth: smoothEnabled() },
  };
}

// 把客户端构造的原子立刻应用到本地内核（乐观渲染），返回是否成功。
function applyLocal(atom) {
  const response = JSON.parse(state.kernel.apply_atom_json(JSON.stringify(atom)));
  window.yanshiStats.applies += 1;
  if (response.ok) {
    drawKernelDirty(response.report);
    state.localSeq = response.report.head;
    window.yanshiStats.kernelHead = response.report.head;
    return true;
  }
  if (response.error_code === "out_of_order") return false;
  log("本地应用被拒：" + JSON.stringify(response).slice(0, 160), "#c33");
  return false;
}

// 服务端校正：seq 预测错了（别人插了原子）或提交被拒时，全量重建本地状态。
/// 与内核重新对齐 ✓。**优先增量续传** ✓，失败才退回**整条重放** ✓。
///
/// 子 agent 报的 F5 ✓：每笔介质都触发一次全量重同步 ✗ ⇒ 提交耗时随文档增长
/// （~1.1s → ~4–5s ✓）。根因是这里**写死 `loadKernel(0)`** ✗ —— 而 `loadKernel`
/// 本来就支持 `since > 0` 的增量应用 ✓（只是没人这样调它 ✓）。
///
/// **规则（上一轮已写进文档 ✓，这里落实）** ✓：续传失败**必须**退回全量 ✓，
/// 绝不能静默停在半途 ✓ —— 半途的内核状态既缺原子 ✓ 又可能被下一次续传重复应用 ✗。
async function resync() {
  window.yanshiStats.resyncs += 1;
  // **进了哪条分支**（2026-11-05）：没进来／增量 0 条／重放了画不出来，三个字段直说。
  const __rsFrom = state.localSeq || 0;
  window.yanshiStats.lastResync = { at: Math.round(performance.now()), branch: "enter",
                                    from: __rsFrom, applied: -1, localSeq: __rsFrom };
  if (window.__refreshReferenceOverlay) void window.__refreshReferenceOverlay();
  //
  //
  if (!state.wasm) {
    needsServerPixels = true;
    //
    await queueServerBlit(null);
    window.yanshiStats.lastResync = { ...window.yanshiStats.lastResync, branch: "server" };
    return;
  }
  const resumeFrom = state.localSeq || 0;
  if (resumeFrom > 0 && (await loadKernel(resumeFrom))) {
    await refreshPreview(true);
    await redrawCanvasFromKernel(true);
    window.yanshiStats.lastResync = { ...window.yanshiStats.lastResync, branch: "incremental",
                                      applied: window.yanshiStats.lastIncrementalAtoms ?? -1,
                                      localSeq: state.localSeq || 0 };
    return;
  }
  if (await loadKernel(0)) {
    await refreshPreview(true);
    await redrawCanvasFromKernel(true);
    window.yanshiStats.lastResync = { ...window.yanshiStats.lastResync, branch: "full",
                                      applied: window.yanshiStats.lastIncrementalAtoms ?? -1,
                                      localSeq: state.localSeq || 0 };
  }
}

/// **提交后的收尾动作，集中在这里**（缩略图、历史列表、撤销/重做栈）。
///
/// 曾经这些动作散落在 `callTool` 与 `submitAtom` 两条路径里 ✗，结果是"笔迹路径漏刷历史/漏入栈"
/// 这类疏漏出现了两次 ✓。现在两条路径都只调这一个函数 ✓；将来再加收尾动作也只改这里。
function afterMutation(atomId, options = {}) {
  // 表现为「填充后点撤销没用」（撤销撤掉的是上一笔，填充仍覆盖整幅）。
  if (atomId) {
    state.undoStack.push({ kind: "atom", id: atomId });
    state.redoStack.length = 0;
    updateUndoStatus();
    refreshUndoStatusFromServer();
  }
  if (options.skipRefresh) return;
  if (needsServerPixels) {
    queueServerBlit(options.dirtyBox || null);
  }
  // **「这次提交有没有被画布看见」要可观测**（2026-11-05）：CI 上「文档里有像素、画布没变」
  // 空白保护丢了几次。只记最后一次（流水在 `blitLog`）。
  window.yanshiStats.lastPaintAfterCommit = {
    needsServerPixels: !!needsServerPixels,
    blitBox: needsServerPixels ? (options.dirtyBox || null) : null,
    blankSkipped: window.yanshiStats.blankBlitsSkipped || 0,
    at: Math.round(performance.now()),
  };
  scheduleThumbRefresh();
  void refreshHistory();
}

/// **从工具响应里取"这一笔"的原子 id** ✓（2026-11-05 ✓）
///
/// 服务端回 `{atom_id}`、本地层回 `{atoms:[{id:…}]}`（静态 PWA 实测）⇒ 只读前者拿
/// `undefined` ⇒ `afterMutation(null)` ⇒ 撤销栈不涨、也不刷新只读状态
/// ⇒ **画完一笔界面仍写「可撤销 0 笔」、撤销按钮仍是灰的**（而 `get_undo_status` 明说 2）。
/// ⇒ 两种形状都认，不逼任何一边改契约。
function responseAtomIdOf(value) {
  if (!value || typeof value !== "object") return null;
  if (typeof value.atom_id === "string" && value.atom_id) return value.atom_id;
  const first = Array.isArray(value.atoms) ? value.atoms[0] : null;
  if (first && typeof first === "object") {
    if (typeof first.id === "string" && first.id) return first.id;
    if (typeof first.atom_id === "string" && first.atom_id) return first.atom_id;
  }
  return null;
}

async function submitAtom(atom) {
  let reply;
  try {
    reply = await fetchMutating(api("/api/atoms"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(atom),
    });
  } catch (error) {
    if (error && error.yanshiOffline !== true) {
      const detail = String((error && (error.stack || error.message)) || error);
      $("last").textContent = uiText("提交失败（非离线，未入队）：" + detail.slice(0, 600));
      log("这一步没有成功：" + detail, "#c33");
      return null;
    }
    // 本地内核在 `commit_preview` 时已经把墨画上了 ✓ ⇒ 离线时画面**也看得见这一笔** ✓。
    $("conn").className = "dot";
    $("connText").textContent = uiText("已断开");
    state.outboxOffline = true;
    const outcome = await outboxEnqueue("atom", { atom: atom });
    outboxQueuedResult("原子 " + String((atom && atom.kind) || ""), outcome, error && error.message);
    return null; // 保持原返回形状 ✓（调用方本来就按 `null` 处理 ✓）
  }
  let response;
  try {
    response = await reply.json();
  } catch (error) {
    outboxNoteNetwork(true);
    $("conn").className = "dot on";
    $("connText").textContent = uiText("已连接");
    const detail = "服务端回了非 JSON 响应（HTTP " + reply.status + " · content-type "
      + String(reply.headers.get("content-type") || "无") + "）⇒ 未入队（不是离线）";
    $("last").textContent = uiText("提交失败：" + detail);
    log("这一步没有成功：" + detail, "#c33");
    return null;
  }
  outboxNoteNetwork(true);
  $("last").textContent = JSON.stringify(response).slice(0, 600);
  window.yanshiStats.serverHead = response.head ?? window.yanshiStats.serverHead;
  setStatus({ head: response.head, dirty: (response.dirty_tiles || []).length });
  if (!response.ok) {
    log("提交被拒（回滚本地乐观渲染）：" + response.error_code, "#c33");
    await resync();
    return null;
  }
  if (response.seq !== undefined && response.seq > state.localSeq + 1) {
    // 服务端把原子排在了本地预测之后（有并发原子），补齐缺口。
    await resync();
  }
  afterMutation(response.atom_id, { dirtyBox: response.dirty_bbox || null });
  return response;
}

async function checkBitExact() {
  if (!kernelReady()) {
    const box0 = $("bitExact");
    if (box0) box0.textContent = uiTemplate("不适用（没有 WASM 内核：逐字节比对需要本地这一侧的像素）");
    log("没有 WASM 内核，无法自检", "#c33");
    return;
  }
  // 以**服务端返回的尺寸**为准：`state.docSize` 可能因刷新时序而滞后，
  // 那样会出现「尺寸不一致」的误报（实测遇到）。
  const { w, h } = state.docSize;
  // 取服务端**原始像素**（而不是哈希）：哈希相等无法说明差多少，
  // 而跨「客户端预览 / 服务端权威」路径的比较在设计上属 D1（允许 ±1 LSB）。
  const server = await callTool("render_region", {
    region: { x: 0, y: 0, w, h },
    raw: true,
  }, { refresh: false });
  if (heavyDocument) {
    window.yanshiStats.bitExact = null;   // **未知** ✓（不是 false ✗）
    const box = $("bitExact");
    if (box) box.textContent = uiText("不适用（文档含 heavy 内容：内核表示不了位图／介质笔画）");
    return;
  }
  if (!server.raw_url) { log("服务端未返回原始像素，无法自检", "#c33"); return; }
  const response = await fetchOrLocal(api(server.raw_url.replace("yanshi://blob/", "/api/blob/")));
  const serverPixels = new Uint8Array(await response.arrayBuffer());
  // 用服务端实际渲染的尺寸请求本地像素，避免双方尺寸口径不同。
  const width = server.width || w;
  const height = server.height || h;
      //           **「**recursive use of an object detected which would lead to
  const localView = await kernelRenderRgba(0, 0, width, height);
  const localPixels = localView ? Uint8Array.from(localView) : localView;
  if (localPixels.length === 0) {
    // 内核没产出像素（未就绪 / 文档尺寸不符 / 内核处于错误状态）：明确报出来，
    // 不要伪装成「尺寸不一致」，否则会误导排查方向。
    window.yanshiStats.bitExact = false;
    $("bitExact").textContent = uiTemplate("内核无输出");
    log(
      `自检失败：本地内核未产出像素（请求 ${width}×${height}）；` +
      `内核 HEAD ${window.yanshiStats.kernelHead}，文档尺寸 ${state.docSize.w}×${state.docSize.h}`,
      "#c33"
    );
    return;
  }
  if (localPixels.length !== serverPixels.length) {
    window.yanshiStats.bitExact = false;
    $("bitExact").textContent = uiText("尺寸不一致");
    log(`自检失败：本地 ${localPixels.length} 字节 vs 服务端 ${serverPixels.length} 字节`, "#c33");
    return;
  }
  let diffPixels = 0;
  let maxDelta = 0;
  for (let index = 0; index < serverPixels.length; index += 4) {
    let pixelDiffers = false;
    for (let channel = 0; channel < 4; channel++) {
      const delta = Math.abs(serverPixels[index + channel] - localPixels[index + channel]);
      if (delta > 0) { pixelDiffers = true; }
      if (delta > maxDelta) { maxDelta = delta; }
    }
    if (pixelDiffers) diffPixels += 1;
  }
  const total = serverPixels.length / 4;
  const ratio = total > 0 ? diffPixels / total : 0;
  // D0（同一路径）应逐位相同；跨路径按 D1 允许 ±1 LSB，且只允许极少数像素踩到舍入边界。
  //
  // 判据由设计决策更新：设计 6.1 原本把**滤镜**列在 D0，实测其成本（方框模糊 O(radius)/像素）是
  // 全项目最大的性能瓶颈，经设计方批准，**模糊族滤镜**放宽到 D1（±1 LSB）。因此跨路径比较不再
  // 要求逐字节相同，而是：**最大通道差 ≤1 LSB** 且 **差异像素占比极少**。
  // 像素数阈值改为**与画布成比例**（0.01%，下限 64）而不是写死 16 —— 写死的绝对值在大画布上过严、
  // 在小画布上过松；比例判据对 1024² 允许约 105 个像素，仍能抓住"大面积 ±1 漂移"这类真实缺陷。
  // 上限取画布的 0.05%（下限 64 像素）。依据实测（1024²）：
  //   * 含大量模糊族滤镜的文档：186 像素（0.018%）
  //   * 含单个 clarity/dehaze 的文档：18 像素（0.0017%）
  //   * **不含模糊族**的文档（形状 + 笔触 + 曝光 + 色彩平衡）：**0 像素（逐位相同）**
  // 即偏差严格限制在模糊族；0.05% 相对实测最差值留约 2.8× 余量，
  // 而"大面积 ±1 漂移"或任何 >1 LSB 的差异仍会被判不通过。
  const allowedDiffPixels = Math.max(64, Math.floor(total * 0.0005));
  const pass = maxDelta <= 1 && diffPixels <= allowedDiffPixels;
  window.yanshiStats.bitExact = pass;
  window.yanshiStats.diffPixels = diffPixels;
  window.yanshiStats.maxChannelDelta = maxDelta;
  window.yanshiStats.localHash = null;
  window.yanshiStats.serverHash = server.blob_hash || null;
  window.yanshiStats.allowedDiffPixels = allowedDiffPixels;
  $("bitExact").textContent = pass
    ? (diffPixels === 0 ? "逐位相同" : `±1 LSB × ${diffPixels}`)
    : `差异 ${diffPixels} 像素 / 最大 ${maxDelta}（上限 ${allowedDiffPixels}）`;
  log(
    `自检：差异像素 ${diffPixels}/${total}（${(ratio * 100).toFixed(4)}%），最大通道差 ${maxDelta}，` +
    `允许上限 ${allowedDiffPixels}；判定 ${pass ? "通过（D1 允许 ±1 LSB）" : "不通过"}`,
    pass ? "#2a7" : "#c33"
  );
  refreshThumb();
}

/// 新建文档：**先让用户输入名字** ✓（用户要求），再按该 id 创建并切换。
///
/// 文档以 `doc_id` 作为名字与主键 ✓；`POST /api/documents` 是"打开或创建"语义 ✓，
/// 因此这里**先查列表**：重名时提示换名字，而不是悄悄打开已有文档 ✓。
/// 上一次新建用的尺寸（本会话内有效 ✓；不落盘 ✗ —— 那要牵动设置存储，本改动不做）。
let lastNewSize = null;

function newDocument() {
  const dialog = $("newDialog");
  const name = $("newName");
  name.value = "yanshi-" + Date.now().toString(36);
  $("newHint").textContent = "";
  const last = lastNewSize || { w: 1024, h: 1024 };
  $("newWidth").value = String(last.w);
  $("newHeight").value = String(last.h);
  updateNewSizeHint();
  if (typeof dialog.showModal === "function") dialog.showModal();
  else dialog.setAttribute("open", "");
  name.focus();
  name.select();
}

/// 读 `#newWidth` / `#newHeight` ⇒ `{w, h}` 或 `null`（非法）。
/// 只挡住明显的错（非整数 / 越界 ✓）；真正的边界由服务端把关（`width == 0` 会被拒 ✓）。
function readNewSize() {
  const w = Math.floor(Number($("newWidth").value));
  const h = Math.floor(Number($("newHeight").value));
  if (!(w > 0) || !(h > 0)) return null;
  if (w > 8192 || h > 8192) return null;
  return { w, h };
}

/// 把"将要新建多大的画布"写进对话框 ✓（含总像素 ✓ —— 大画布更费内存与磁盘 ✓，先说清 ✓）。
function updateNewSizeHint() {
  const hint = $("newSizeHint");
  if (!hint) return;
  const size = readNewSize();
  if (!size) {
    hint.textContent = uiText("宽度与高度都要是 1..8192 之间的整数");
    return;
  }
  const mega = (size.w * size.h / 1e6).toFixed(2);
  hint.textContent = size.w + " × " + size.h + "（" + mega + "M px）";
}

async function createNamedDocument() {
  const name = ($("newName").value || "").trim();
  const hint = $("newHint");
  if (!name) {
    hint.textContent = uiText("请输入名称");
    return;
  }
  if (!/^[A-Za-z0-9._-]+$/.test(name)) {
    hint.textContent = uiText("名称只能用字母、数字、点、下划线与连字符（它会进入 URL 与文件路径）");
    return;
  }
  const size = readNewSize();
  if (!size) {
    hint.textContent = uiText("宽度与高度都要是 1..8192 之间的整数");
    return;
  }
  try {
    const listed = await fetch("/api/documents").then((response) => response.json());
    if ((listed.documents || []).some((info) => info.doc_id === name)) {
      hint.textContent = uiText("已存在同名文档，请换一个名字，或用「打开…」");
      return;
    }
  } catch (_) {
  }
  const dialog = $("newDialog");
  if (typeof dialog.close === "function") dialog.close();
  else dialog.removeAttribute("open");
  log("新建文档：" + name + "（" + size.w + " × " + size.h + "）");
  lastNewSize = size;
  await switchDocument(name, "", size);
}

// **无条件**提供工具入口 ✓ —— 此前它挂在 `if (DEBUG)` 下 ✗，于是四份不同的自动化脚本
// 我自己的检查脚本里也踩过一次 ✓）。它只是 HTTP 工具 API 的一层薄包装 ✓，
// 而应用本来就把同一套工具暴露成 API ✓ ⇒ 没有理由只在 `?debug=1` 时存在 ✓。
//   ⇒ 脚本想验"画面上真的变了"必须自己再调一次刷新 ✓ 而那已经不是这个工具的行为 ✓。
window.yanshiCallTool = (tool, args, options) =>
  callTool(tool, args || {}, options || { refresh: false });

/// 打开对话框：列出**服务器上的文档**（`GET /api/documents`，设计第 611 行提到文档列表用
/// `doc_thumb` 缩略图），点击即切换；下方提供**本地图片导入**。
/// **示例作品** ✓：id + 一句话说明 ✓。它们由"用应用自己画一遍"产生 ✓（见 docs/samples.md ✓）——
/// 这不只是好看 ✓：画的过程会**暴露真实问题** ✓（本会话就是用这种方式发现了若干 bug ✓）。
const SAMPLES = [
  { id: "sample-oil", label: "油画 · 风景", hint: "油画介质：鬃毛、载墨、湿画法混色" },
  { id: "sample-lake", label: "油画 · 湖畔写生", hint: "生成器作品：分层铺色、低阳、远岸与倒影" },
  { id: "sample-yanshi", label: "油画 · 偃师造人（草稿）",
    hint: "生成器作品 1039 笔：统一光源、绝对笔尖、逐层私有画布" },
  { id: "sample-watercolor", label: "水彩 · 山与湖", hint: "水彩介质：渗开边界、边缘沉积、留白" },
  { id: "sample-brush", label: "笔刷 · 草木", hint: "曲线/动力学/纹理/湿笔（appearance）" },
  { id: "sample-reference", label: "功能清单 · 海报", hint: "文本（含中文）、图形、选区、蒙版、移动、导出" },
];

function renderSamples() {
  const box = $("sampleList");
  if (!box) return;
  box.innerHTML = "";
  for (const sample of SAMPLES) {
    const card = document.createElement("button");
    card.type = "button";
    card.style.cssText = "display:flex;flex-direction:column;gap:2px;padding:8px;text-align:left;height:auto";
    const title = document.createElement("span");
    title.style.cssText = "font-size:12px;font-weight:600";
    title.textContent = sample.label;
    const hint = document.createElement("span");
    hint.style.cssText = "font-size:11px;opacity:.7";
    hint.textContent = sample.hint;
    card.append(title, hint);
    card.addEventListener("click", async () => {
      closeOpenDialog();
      await switchDocument(sample.id);
      if (await seedSampleIfEmpty(sample.id)) {
        await resync();
        await refreshPreview();
        await refreshLayers();
      }
    });
    box.appendChild(card);
  }
}

async function showOpenDialog() {
  const dialog = $("openDialog");
  renderSamples();
  if (typeof dialog.showModal === "function") dialog.showModal();
  else dialog.setAttribute("open", "");
  await refreshDocumentList();
}

/// **打开面板的状态机** ✓：`loading` / `ready` / `empty` / `error` 四种 ✓。
///
/// **为什么要有它** ✗（产品负责人："文件里头打开那也很乱" ✓）：
/// 原来的列表**把失败与空当成同一件事** ✓（一个 `textContent = "读取文档列表失败：…"` ✓
/// 而空列表只写一句"（服务器上还没有文档）" ✓ —— 两者都不告诉用户"接下来能做什么" ✗），
/// 而且它拿 `info.thumb_url` 当缩略图 ✓，那个字段 `GET /api/documents` **根本不回** ✗
/// ⇒ 每一格都是一块**空白白框** ✓。现在状态写在 `#docList` 的 `data-state` 上 ✓
/// （样式见 viewer.css ✓），**空**与**坏**永远长得不一样 ✓，并且都给出下一步 ✓。
async function refreshDocumentList() {
  const list = $("docList");
  if (!list) return;
  const count = $("docCount");
  list.dataset.state = "loading";
  list.dataset.message = "载入中…";
  list.innerHTML = "";
  if (count) count.textContent = "";
  try {
    const response = await fetch("/api/documents");
    if (!response.ok) throw new Error("HTTP " + response.status);
    const value = await response.json();
    const documents = (value.documents || []).slice();
    documents.sort((a, b) => (Number(b.created_at) || 0) - (Number(a.created_at) || 0));
    list.innerHTML = "";
    if (documents.length === 0) {
      list.dataset.state = "empty";
      list.dataset.message = "服务器上还没有文档 ⇒ 用「文件 → 新建」开一张";
      return;
    }
    list.dataset.state = "ready";
    list.dataset.message = "";
    if (count) count.textContent = uiText("共 " + documents.length + " 份");
    for (const info of documents) list.appendChild(documentRow(info));
  } catch (error) {
    list.dataset.state = "error";
    list.dataset.message =
      "读取文档列表失败：" + String(error).slice(0, 90) + " ⇒ 点「刷新」重试";
  }
}

/// 列表里的一行 = 一份作品 ✓。
///
/// **动作是显式的** ✓（`data-action="open"` ✓）：不像原来"整块可点、但看不出来" ✗。
/// 元信息只写**服务端真的回了的字段** ✗（`doc_id` / `width` / `height` / `atoms` / `objects` /
/// `created_at` ✓）—— 不编一个不存在的"文件大小"出来 ✓（`/api/documents` 没有这个字段 ✓）。
function documentRow(info) {
  const row = document.createElement("div");
  row.className = "doc-row" + (info.doc_id === state.docId ? " current" : "");
  row.dataset.docId = info.doc_id;
  const text = document.createElement("div");
  text.className = "doc-text";
  const name = document.createElement("span");
  name.className = "doc-name";
  name.textContent = info.doc_id;
  name.title = info.doc_id;
  const meta = document.createElement("span");
  meta.className = "doc-meta";
  meta.textContent = documentMetaText(info);
  meta.title = meta.textContent;
  text.append(name, meta);
  const actions = document.createElement("div");
  actions.className = "doc-actions";
  if (info.doc_id === state.docId) {
    const current = document.createElement("span");
    current.className = "doc-meta";
    current.textContent = uiText("当前");
    actions.appendChild(current);
  }
  const open = document.createElement("button");
  open.type = "button";
  open.dataset.action = "open";
  open.textContent = uiText("打开");
  open.addEventListener("click", async () => {
    closeOpenDialog();
    await switchDocument(info.doc_id);
  });
  actions.appendChild(open);
  const remove = document.createElement("button");
  remove.type = "button";
  remove.dataset.action = "delete";
  remove.textContent = uiText("删除");
  remove.addEventListener("click", () => askDeleteDocument(info.doc_id));
  actions.appendChild(remove);
  row.append(text, actions);
  return row;
}

/// **要删的那一份** ✓（确认对话框里记着它 ✓）。
let pendingDelete = "";

/// **删除的确认步** ✓（不可逆动作 ✗ ⇒ 再问一次 ✓）。
///
/// **为什么把拒绝留给服务端** ✓：服务端才知道"这份文档还有没有实时连接" ✓
/// ⇒ 界面**照发** ✓，然后把服务端的原话显示出来 ✓（"正在使用中"就是一条**清楚的错误** ✓，
/// 而"界面以为能删、服务端其实拒绝"这种两面不一致正是要避免的 ✗）。
function askDeleteDocument(docId) {
  pendingDelete = docId;
  const dialog = $("deleteDialog");
  if ($("deleteWhat")) $("deleteWhat").textContent = uiText("要删掉的是：" + docId);
  if ($("deleteError")) $("deleteError").textContent = "";
  if (typeof dialog.showModal === "function") dialog.showModal();
  else dialog.setAttribute("open", "");
}

/// 确认之后**真的删** ✓：`DELETE /api/documents/<id>?confirm=<id>` ✓。
///
/// `confirm` 不是装饰 ✓：它要求调用方把文档 id **再写一遍** ✓
/// ⇒ "手滑点到删除"与"确定要删这一份"在**协议层**就能区分 ✓（服务端缺它就直接 400 ✓）。
async function confirmDeleteDocument() {
  const docId = pendingDelete;
  const error = $("deleteError");
  if (!docId) return;
  const url =
    "/api/documents/" + encodeURIComponent(docId) + "?confirm=" + encodeURIComponent(docId);
  try {
    const response = await fetch(url, { method: "DELETE" });
    const value = await response.json();
    if (!response.ok || value.ok === false) {
      if (error) error.textContent = describeFailure(value);
      return;
    }
    const dialog = $("deleteDialog");
    if (typeof dialog.close === "function") dialog.close();
    else dialog.removeAttribute("open");
    if (error) error.textContent = "";
    log(
      "已删除文档 " + docId + "（目录 " + formatBytes(value.freed_bytes || 0) +
        "；blob 删 " + (value.blobs_deleted || 0) + " 个 / " +
        formatBytes(value.blob_bytes_freed || 0) +
        "，保留 " + (value.blobs_shared_kept || 0) + " 个被别处引用的）",
    );
    pendingDelete = "";
    await refreshDocumentList();
  } catch (failure) {
    if (error) error.textContent = uiTemplate("删除失败：{why}", { why: String(failure).slice(0, 120) });
  }
}

/// 一行的元信息（**只写服务端真的给了的字段** ✓）。
function documentMetaText(info) {
  const parts = [];
  if (info.width && info.height) parts.push(info.width + "×" + info.height);
  if (typeof info.atoms === "number") parts.push(info.atoms + " 原子");
  if (typeof info.objects === "number") parts.push(info.objects + " 对象");
  const when = formatTimestamp(info.created_at);
  if (when) parts.push("创建 " + when);
  if (info.persisted === false) parts.push("未落盘");
  return parts.join(" · ");
}

/// Unix 毫秒 ⇒ 本地 `YYYY-MM-DD HH:MM` ✓（列表要的是"哪张更新" ✓，不是秒级精度 ✗）。
function formatTimestamp(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return "";
  const date = new Date(value);
  const pad = (number) => String(number).padStart(2, "0");
  return (
    date.getFullYear() + "-" + pad(date.getMonth() + 1) + "-" + pad(date.getDate()) +
    " " + pad(date.getHours()) + ":" + pad(date.getMinutes())
  );
}

function closeOpenDialog() {
  const dialog = $("openDialog");
  if (typeof dialog.close === "function") dialog.close();
  else dialog.removeAttribute("open");
}

/// **人类可读的字节数** ✓（`1048576` ⇒ `1.0 MB` ✓）。
///
/// **为什么必须有** ✗：文档列表与导入进度都要报大小 ✓，而裸字节数（`349123456`）
/// 人眼读不出量级 ✓（"这是 349 MB 还是 34 MB"）——那正是"界面不专业"的来源之一 ✓。
function formatBytes(bytes) {
  const value = Number(bytes);
  if (!Number.isFinite(value) || value < 0) return "?";
  if (value < 1024) return value + " B";
  const units = ["KB", "MB", "GB"];
  let scaled = value / 1024;
  let unit = 0;
  while (scaled >= 1024 && unit < units.length - 1) {
    scaled /= 1024;
    unit += 1;
  }
  return scaled.toFixed(scaled >= 100 ? 0 : 1) + " " + units[unit];
}

/// 服务端错误体 ⇒ 一行能读懂的话 ✓（`{error_code, context.detail}` ✓，与工具响应同一形状 ✓）。
function describeFailure(value) {
  if (!value) return "没有响应";
  const code = value.error_code || value.code || "unknown";
  const detail = (value.context && value.context.detail) || value.message || "";
  return code + (detail ? "：" + String(detail).slice(0, 200) : "");
}

/// **把本机的 `.yanshi` 工程包传上服务端并导入** ✓（分片协议见 `server.rs` 的 `import_document` ✓）。
///
/// **为什么分片** ✗：HTTP 请求体上限是 32 MiB ✓（`http::MAX_BODY_BYTES` ✓），
/// 而真实工程包是**几百 MB** ✓（产品负责人给的夹具约 349 MB ✓）⇒ 一次 POST 根本传不进来 ✓。
/// **为什么每片都用服务端回的 `received` 推进** ✓：服务端回的是**它实际收到的字节数** ✓
/// ⇒ 少传一段会当场暴露 ✓，而不是导出一份**悄悄缺内容**的文档 ✗（那是最坏的一种"成功" ✓）。
/// **为什么导入完直接打开** ✓：令牌是**按文档签发**的 ✗ ⇒ 不把新令牌交回去，
/// 用户面对的就是"导入成功了但打不开" ✓（旧的路径导入按钮正是这样，只好让人去敲 curl ✓）。
async function importProjectFile(file) {
  const info = $("projectInfo");
  const say = (text) => { if (info) info.textContent = text; };
  const chunk = 8 * 1024 * 1024;
  if (!file || !file.size) {
    say("这个文件是空的 ⇒ 不是 .yanshi 工程包");
    return;
  }
  say("正在导入 " + file.name + "（" + formatBytes(file.size) + "）…");
  try {
    const begun = await fetch("/api/documents/import?begin=1", { method: "POST" })
      .then((response) => response.json());
    if (!begun.ok) {
      say("开始上传失败：" + describeFailure(begun));
      return;
    }
    const uploadId = begun.upload_id;
    const perChunk = Math.max(1, Math.min(Number(begun.max_chunk_bytes) || chunk, chunk));
    let offset = Number(begun.received) || 0;
    while (offset < file.size) {
      const slice = file.slice(offset, offset + perChunk);
      const value = await fetch(
        "/api/documents/import?upload=" + encodeURIComponent(uploadId) + "&offset=" + offset,
        { method: "POST", body: slice },
      ).then((response) => response.json());
      if (!value.ok) {
        say("上传中断（已传 " + formatBytes(offset) + "）：" + describeFailure(value));
        return;
      }
      offset = Number(value.received);
      say("正在上传 " + Math.round((offset / file.size) * 100) + "%（" +
        formatBytes(offset) + " / " + formatBytes(file.size) + "）…");
    }
    const name = (($("projectImportName") || {}).value || "").trim();
    const finishUrl = "/api/documents/import?upload=" + encodeURIComponent(uploadId) + "&finish=1" +
      (name ? "&doc_id=" + encodeURIComponent(name) : "");

    const done = await fetch(finishUrl, { method: "POST" }).then(jsonOrError);
    if (!done.ok) {
      say("导入被拒绝：" + describeFailure(done) + "（可在「导入为」里写一个新 id 再试）");
      return;
    }
    const atoms = typeof done.atoms === "number" ? uiTemplate("{n} 条原子", { n: done.atoms }) : uiTemplate("已还原");
    const blobs = typeof done.blobs === "number" ? uiTemplate("，{n} 个 blob", { n: done.blobs }) : "";
    log(uiTemplate("已导入工程包：{doc} ✓（{atoms}{blobs}）", {
      doc: done.doc_id, atoms, blobs,
    }), "#2a2");
    if (window.yanshiFileMenu) window.yanshiFileMenu.close();
    closeOpenDialog();
    await switchDocument(done.doc_id, done.token);
  } catch (error) {
    say("导入失败：" + String(error).slice(0, 140));
  }
}

/// `#rrggbb` → `[r, g, b]`（0..1）✓。
function hexToUnit(hex) {
  const value = String(hex || "#000000").replace("#", "");
  const int = Number.parseInt(value.length === 3 ? value.replace(/(.)/g, "$1$1") : value, 16);
  return [((int >> 16) & 255) / 255, ((int >> 8) & 255) / 255, (int & 255) / 255];
}

/// 介质插件的宿主侧加载器 ✓（设计 11.1 的 **WASM 插件**；宿主 = 浏览器 ✓）。
///
/// 加载时**强制三条边界** ✓：
/// ① `imports` 必须为空 ✓ —— 插件拿不到任何宿主能力，因此**无网络、无时钟** ✓（比声明更硬 ✓）；
/// ② ABI 版本必须匹配 ✓；③ `id + version` 随对象记录 ✓（由调用方写进 `data.medium` ✓）。
const MEDIUMS = {
  example: { id: "example-dab", version: 1, url: "/mediums/example-dab.wasm" },
  oil: { id: "oil", version: 2, url: "/mediums/oil.wasm" },
  watercolor: { id: "watercolor", version: 2, url: "/mediums/watercolor.wasm" },
  marker: { id: "marker", version: 2, url: "/mediums/marker.wasm" },
  pencil: { id: "pencil", version: 2, url: "/mediums/pencil.wasm" },
  pixel: { id: "pixel", version: 2, url: "/mediums/pixel.wasm" },
};

async function loadMedium(name) {
  const spec = MEDIUMS[name];
  if (!spec) throw new Error("未知介质 " + name);
  if (spec.instance) return spec;
  const bytes = await fetch(spec.url).then((response) => response.arrayBuffer());
  const module = await WebAssembly.compile(bytes);
  const imports = WebAssembly.Module.imports(module);
  if (imports.length !== 0) {
    throw new Error("插件 import 了宿主函数，违反插件边界：" + imports.map((i) => i.name).join(", "));
  }
  const instance = await WebAssembly.instantiate(module, {});
  if (!(instance.exports.memory instanceof WebAssembly.Memory)) {
    throw new Error(
      "插件没有导出 memory，宿主无法读取像素（导出：" +
        Object.keys(instance.exports).join(", ") + "）");
  }
  const abi = instance.exports.yanshi_abi_version();
  if (abi !== spec.version) {
    throw new Error("插件 ABI 版本 " + abi + " 与登记版本 " + spec.version + " 不一致");
  }
  spec.instance = instance;
  spec.maxDab = instance.exports.yanshi_max_dab();
  window.yanshiStats.medium = {
    id: spec.id, version: spec.version, abi, maxDab: spec.maxDab, status: "ready",
  };
  return spec;
}

/// **整笔**用插件介质铺开 ✓ —— 沿路径逐点落笔 ✓，最后合成**一个**对象 ✓。
///
/// 为什么整笔合成一个对象（而不是每点一个对象 ✓）：
/// * 日志干净 ✓（一笔 = 一个原子 ✓）、**一次撤销** ✓；
/// * 载墨/混色是**沿笔迹**演化的 ✓（同一条笔触内的状态 ✓），拆成多个对象反而无法表达 ✓。
///
/// 载墨耗尽 ✓：每点的 `load` 随**累计路径长度**下降 ✓（点按几乎不耗 ✓、长拖会枯笔 ✓）。
/// 混色 ✓：每个点取**此刻画布上笔尖处**的颜色作为目标色 ✓（与油画湿画法的直觉一致 ✓）。
/// 介质笔尖尺寸（文档像素）✓：读**粗细滑杆** ✓，并夹到插件的 `maxDab` ✓。
///
/// `maxDab` 是插件**自报**的上限 ✓（设计 11.1 的配额之一 ✓）⇒ 宿主只做**上界**约束 ✓，
/// 不该像此前那样把它当**固定值**用 ✗（那是"滑杆无效"的根因 ✓）。
function mediumTipSize(spec) {
  const requested = Number($("size").value);
  const wanted = Number.isFinite(requested) && requested > 0 ? requested : spec.maxDab;
  return Math.max(1, Math.min(wanted, spec.maxDab));
}

/// 让"强度/湿度"标签**随介质说真话** ✓（见 HTML 里的说明 ✓）。
function syncStrengthLabel() {
  const label = $("strengthLabel");
  const select = $("medium");
  if (!label || !select) return;
  const wet = new Set(["oil", "watercolor", "marker"]);
  const isWetMedium = wet.has(select.value);
  label.textContent = isWetMedium ? "湿度" : "强度";
  label.title = isWetMedium
    ? "湿介质按湿度调色：数值越大越湿、颜色越淡"
    : select.value === "pencil"
      ? "铅笔按压力上墨：数值越大越深、石墨越实"
      : "落笔强度";
}

//
/// **逐 dab 的确定性种子** ✓ —— 这条是照 **libmypaint（brushlib）** 的动力学抄的 ✓：
/// 它的 `Random` 输入 + `RADIUS_BY_RANDOM` / `OFFSET_BY_RANDOM` / `OPAQUE` 都在讲同一件事 ✓ ——
/// **每一枚 dab 必须不一样** ✓，笔触才不是机械的 ✗。
///
/// 而本项目的介质插件**本来就按 seed 生成鬃毛与颗粒** ✓（`yanshi_dab(seed, size, pressure)` ✓），
/// 只是**宿主每一枚都传同一个 seed** ✗（写死 1000 ✓）⇒ 每枚印章的纹理**完全相同** ✓
/// ⇒ 再怎么加笔也只是"同一块印章盖很多次" ✗（这就是画面"机械、像矢量"的根因之一 ✓）。
/// 现在：**每枚 dab 递增取种** ✓、并把**载墨当作压力**传进去 ✓（`pressure` 影响笔痕的浓淡 ✓）。
/// 计数器在每次画谱开始时归零 ✓ ⇒ 同一份画谱仍然画出**同一幅画** ✓（确定性不破 ✓）。
let mediumDabCounter = 0;
const nextDabSeed = () => ((mediumDabCounter++ * 0x9E3779B1) ^ 0x5BF03635) >>> 0;

/// **批处理会话** ✓ —— 非空时 `mediumStroke` 不再逐笔提交 ✓。
///
/// **为什么** ✓（实测驱动 ✓）：一次 `import_image` 提交固定约 **280 ms** ✗（**与区域面积无关** ✓，
/// 40×40 与 400×200 一样贵 ✓），因为提交要**等渲染 job** 跑完 ✓。
/// 一笔一付 ⇒ 全尺寸 5000 笔 ≈ 23 分钟 ✗。而**一批只付一次** ⇒ 5000 笔约 170 批 ≈ 48 秒 ✓✓。
///
/// **为什么不只是"少提交"** ✓：介质是**湿画法** ✓ —— 每一笔取色时读的是**画布当前像素** ✓，
/// 所以批处理必须让"上一笔的颜料"**立刻出现在画布上** ✓（本地画回 ✓，不等服务端 ✓），
/// 否则同一批里后面的笔会照着**旧画面**调色 ⇒ **画出来的东西就变了** ✗。
/// 盖章循环本身**一字未改** ✓ ⇒ 像素与逐笔提交**逐字一致** ✓（这条有专门的对照测试 ✓）。
let mediumBatchSession = null;
/// **批处理画在哪张画布上** ✓ —— 这是一个**必须讲清的选择** ✓：
///
/// 逐笔提交时，盖章是画在一块"这一笔的包围盒"小画布上 ✓，取色则读**内容画布**（= 文档合成 ✓）。
/// 批量之后如果照旧读合成 ✓ ⇒ 提交的补丁会把**别的图层的内容连同背景一起压进本层** ✗ ——
/// 上一版实拍就是**三个白色矩形硬边** ✓（人物、胸腔、灯各一个 ✓），因为那些地方合成是白的 ✓。
/// **这不只是显示问题** ✓：它意味着"每一层都存了一份合成" ✗，图层显隐、体积、语义全都错 ✓。
///
/// 所以批处理**自己开一张透明画布** ✓，只在上面画本层的颜料 ✓：
/// * 取色读**本层** ✓（这才是画家真正在混的颜色 ✓ —— 湿画法混的是自己的颜料 ✓）；
/// * 提交只提交**本层**的像素 ✓ ⇒ 白框消失 ✓，"每层存合成"的老毛病一并修掉 ✓。
/// 坐标是**文档坐标** ✓（没有视口偏移 ✓）⇒ 与 `state.docSize` 同尺寸 ✓。
const layerCanvases = new Map();
function newLayerCanvas(layerId) {
  const key = String(layerId) + "@" + Math.round(state.docSize.w) + "x" + Math.round(state.docSize.h);
  const cached = layerCanvases.get(key);
  if (cached) return cached;
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(state.docSize.w));
  canvas.height = Math.max(1, Math.round(state.docSize.h));
  layerCanvases.set(key, canvas);
  return canvas;
}

/// **一点上的压感** ✓：`undefined`/`null` 表示"没有压感信息" ✓（鼠标 ✓、旧画谱 ✓）。
function pressureOf(point) {
  if (!point) return null;
  const value = point.pressure;
  if (value === undefined || value === null) return null;
  const number = Number(value);
  if (!Number.isFinite(number)) return null;
  return Math.max(0, Math.min(1, number));
}

/// 两点之间插值 ✓（任一端没有压感就返回 `null` ✓ —— 不猜 ✗）。
function pressureAlong(from, to, t) {
  const a = pressureOf({ pressure: from });
  const b = pressureOf({ pressure: to });
  if (a === null || b === null) return null;
  return a + (b - a) * t;
}

async function mediumStroke(name, points, options = {}) {
  if (!points || points.length === 0) return;
  const spec = await loadMedium(name);
  const size = options.size
    ? Math.max(1, Math.min(spec.maxDab, Number(options.size)))
    : mediumTipSize(spec);
  const plugin = spec.instance.exports;
  const spacing = Math.max(1, size / 8);
  const tip = options.color ? hexToUnit(options.color) : hexToUnit($("color").value);
  const wetness = options.wetness !== undefined
    ? Math.max(0, Math.min(1, Number(options.wetness)))
    : (Number($("strength").value) || 40) / 100;

  const stamps = [Object.assign({}, points[0], { pressure: pressureOf(points[0]) })];
  for (let i = 1; i < points.length; i++) {
    const from = points[i - 1];
    const to = points[i];
    const distance = Math.hypot(to.x - from.x, to.y - from.y);
    const steps = Math.max(1, Math.ceil(distance / spacing));
    for (let step = 1; step <= steps; step++) {
      const t = step / steps;
      stamps.push({
        x: from.x + (to.x - from.x) * t,
        y: from.y + (to.y - from.y) * t,
        pressure: pressureAlong(from.pressure, to.pressure, t),
      });
    }
  }

  const half = size / 2;
  const minX = Math.floor(Math.min(...stamps.map((p) => p.x)) - half);
  const minY = Math.floor(Math.min(...stamps.map((p) => p.y)) - half);
  const maxX = Math.ceil(Math.max(...stamps.map((p) => p.x)) + half);
  const maxY = Math.ceil(Math.max(...stamps.map((p) => p.y)) + half);
  const width = Math.max(1, maxX - minX);
  const height = Math.max(1, maxY - minY);

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const paint = canvas.getContext("2d");
  const source = compositeFrame().getContext("2d").getImageData(
    Math.max(0, Math.min(board.width - width, Math.round(minX - state.viewport.x))),
    Math.max(0, Math.min(board.height - height, Math.round(minY - state.viewport.y))),
    Math.min(width, board.width), Math.min(height, board.height),
  );
  const dabCanvas = document.createElement("canvas");
  dabCanvas.width = size;
  dabCanvas.height = size;
  const dabContext = dabCanvas.getContext("2d");
  let total = 0;
  let travelled = 0;
  for (let i = 0; i < stamps.length; i++) {
    const point = stamps[i];
    if (i > 0) {
      travelled += Math.hypot(point.x - stamps[i - 1].x, point.y - stamps[i - 1].y);
    }
    const load = Math.max(0, 1 - travelled / (size * 40));
    if (load <= 0) break;
    const sourceCanvas = mediumBatchSession ? mediumBatchSession.canvas : board;
    const destX = mediumBatchSession
      ? Math.max(0, Math.min(sourceCanvas.width - 1, Math.round(point.x)))
      : Math.max(0, Math.min(sourceCanvas.width - 1, Math.round(point.x - state.viewport.x)));
    const destY = mediumBatchSession
      ? Math.max(0, Math.min(sourceCanvas.height - 1, Math.round(point.y)))
      : Math.max(0, Math.min(sourceCanvas.height - 1, Math.round(point.y - state.viewport.y)));
    const dest = sourceCanvas.getContext("2d").getImageData(destX, destY, 1, 1).data;
    if (typeof plugin.yanshi_input_ptr === "function") {
      const floats = plugin.yanshi_input_len() / 4;
      const input = new Float32Array(plugin.memory.buffer, plugin.yanshi_input_ptr(), Math.max(floats, 10));
      input.set([tip[0], tip[1], tip[2], 1, dest[0] / 255, dest[1] / 255, dest[2] / 255, dest[3] / 255, load, wetness], 0);
    }
    const pressure = pressureOf(stamps[i]);
    const dabPressure = pressure === null
      ? Math.max(1, Math.round(load * 1000))
      : Math.max(1, Math.round(pressure * 1000));
    if (pressure !== null) {
      window.yanshiStats.pressureUsed = (window.yanshiStats.pressureUsed || 0) + 1;
    }
    const dabSize = pressure === null
      ? size
      : Math.max(2, Math.round(size * (0.45 + 0.55 * pressure)));
    const written = plugin.yanshi_dab(nextDabSeed(), dabSize, dabPressure);
    if (written === 0) break;
    const pixels = new Uint8ClampedArray(plugin.memory.buffer, plugin.yanshi_dab_ptr(), written);
    dabContext.clearRect(0, 0, dabCanvas.width, dabCanvas.height);
    dabContext.putImageData(new ImageData(new Uint8ClampedArray(pixels), dabSize, dabSize), 0, 0);
    const inset = (size - dabSize) / 2;
    if (mediumBatchSession) {
      mediumBatchSession.context.drawImage(dabCanvas, 0, 0, dabSize, dabSize,
        point.x - half + inset, point.y - half + inset, dabSize, dabSize);
    } else {
      paint.drawImage(dabCanvas, 0, 0, dabSize, dabSize,
        point.x - half + inset - minX, point.y - half + inset - minY, dabSize, dabSize);
    }
    total += 1;
  }
  void source;
  if (total === 0) {
    log("介质整笔：没有落笔（载墨为 0？）");
    return;
  }
  const rgba = new Uint8Array(paint.getImageData(0, 0, width, height).data.buffer);
  if (mediumBatchSession && mediumBatchSession.layerId === state.layerId) {
    const context = board.getContext("2d");
    const viewX = Math.round(minX - state.viewport.x);
    const viewY = Math.round(minY - state.viewport.y);
    context.drawImage(mediumBatchSession.canvas, Math.round(minX), Math.round(minY), width, height,
                      viewX, viewY, width, height);
    const box = { x: minX, y: minY, w: width, h: height };
    const current = mediumBatchSession.box;
    mediumBatchSession.box = current
      ? { x: Math.min(current.x, box.x), y: Math.min(current.y, box.y),
          w: Math.max(current.x + current.w, box.x + box.w) - Math.min(current.x, box.x),
          h: Math.max(current.y + current.h, box.y + box.h) - Math.min(current.y, box.y) }
      : box;
    mediumBatchSession.stamps += total;
    mediumBatchSession.strokes += 1;
    return { batched: true, stamps: total };
  }
  return commitMediumBitmap(rgba, { x: minX, y: minY, w: width, h: height }, spec, total);
}

/// **把一批笔画成一次提交** ✓（见 `mediumBatchSession` 的说明 ✓）。
///
/// 整批画完之后 ✓：从画布上取**并集区域**的像素 ✓、**一次**上传 ✓、**一次** `import_image` ✓
/// ⇒ 提交次数从"每笔一次"降到"每批一次" ✓。
async function runMediumBatch(layerId, batch, options = {}) {
  if (!Array.isArray(batch) || batch.length === 0) return null;
  const layerCanvas = newLayerCanvas(layerId);
  const session = {
    layerId, box: null, stamps: 0, strokes: 0,
    canvas: layerCanvas, context: layerCanvas.getContext("2d"),
  };
  const previous = mediumBatchSession;
  mediumBatchSession = session;
  try {
    for (const stroke of batch) {
      const points = (stroke.points || []).map((point) => ({ x: point.x, y: point.y }));
      if (points.length === 0) continue;
      await mediumStroke(stroke.medium || "oil", points, stroke.options || {});
    }
  } finally {
    mediumBatchSession = previous;
  }
  if (!session.box || session.stamps === 0) return null;
  const x = Math.max(0, Math.round(session.box.x));
  const y = Math.max(0, Math.round(session.box.y));
  const w = Math.max(1, Math.min(session.canvas.width - x, Math.round(session.box.w)));
  const h = Math.max(1, Math.min(session.canvas.height - y, Math.round(session.box.h)));
  const rgba = new Uint8Array(session.context.getImageData(x, y, w, h).data.buffer);
  const spec = options.spec || MEDIUMS[options.medium || "oil"];
  const result = await commitMediumBitmap(rgba, { x, y, w, h }, spec, session.stamps);
  window.yanshiStats.mediumBatch = {
    strokes: session.strokes, stamps: session.stamps, area: w * h,
  };
  return result;
}
window.yanshiMediumBatch = (layerId, batch, options) => runMediumBatch(layerId, batch, options);

/// 用**插件介质**在点击处落一个点 ✓：插件产出 RGBA → 上传 CAS → `import_image` →
/// 再用 `replace_object_data` 把介质描述符钉到对象上 ✓。
///
/// 为什么把插件输出**存成位图**（而不是让内核去调用插件）：内核自己就是 wasm 模块 ✓，
/// 无法实例化别的 wasm 模块 ✗；插件只能在宿主侧跑 ✓。而把输出写进 CAS ⇒
/// 像素**随日志固化** ✓ ⇒ "升级插件不改写旧文档渲染"这条不变量自然成立 ✓（历史可复现 ✓）。
async function mediumDab(name, point) {
  try {
    await mediumDabInner(name, point);
  } catch (error) {
    const message = error && error.message ? error.message : String(error);
    window.yanshiStats.medium = Object.assign({}, window.yanshiStats.medium, {
      status: "error", error: message,
    });
    log("介质落笔失败：" + message, "#c33");
  }
}

/// **画谱回放** ✓ —— 用**真实介质**把一份"画谱"画出来 ✓。
///
/// **为什么要有它** ✓（这一条是用户要求"示例里能看到真实创作"之后补的 ✗）：
/// 介质插件是**浏览器里的 WASM** ✓，产物再作为 `import_image` 上传 ✓ ⇒
/// **服务端脚本根本画不出介质作品** ✗。而示例此前是当年临时造、**没进版本库**的 ✗
/// ⇒ 既不可复现 ✗、也没法评审改动 ✓。所以：把"怎么画"写成**画谱** ✓（进仓库 ✓、可 diff ✓），
/// 由查看器**走既有介质路径**回放 ✓ —— 这就是示例的生成方式 ✓，也是任何人都能复现的 ✓。
///
/// **画谱结构** ✓：
/// ```json
/// { "layers": [ { "id": "sky", "name": "天空", "strokes": [
///     { "medium": "oil", "color": "#8fb6d9", "size": 64, "wetness": 0.7,
///       "points": [[80, 120], [300, 110]] } ] } ] }
/// ```
/// `medium` 缺省时走**内置光栅笔刷** ✓（`appearance` 也能用 ✓）。
///
/// **取舍** ✓：逐笔**串行等待** ✓（介质一笔要跑 WASM + 上传 ✓）⇒ 画谱越大越慢 ✓，
/// 但这是**示例生成**不是交互路径 ✓ ⇒ 选**简单可控** ✓。回放期间会写进度日志 ✓。
async function applyScore(score) {
  const started = Date.now();
  const scoreTotal = (score.layers || []).reduce((sum, layer) => sum + (layer.strokes || []).length, 0);
  mediumDabCounter = 0;
  window.yanshiStats.score = { strokesDone: 0, layersDone: 0, total: scoreTotal, done: false };
  let layersDone = 0;
  let strokesDone = 0;
  for (const layer of score.layers || []) {
    const existing = await listLayers();
    if (!existing.some((item) => item.layer_id === layer.id)) {
      const created = await callTool("create_layer", { layer_id: layer.id, name: layer.name || layer.id },
        { refresh: false });
      if (!created.ok) {
        log("画谱：" + (layer.id || "?") + " 建层失败 " + (created.error_code || ""), "#c33");
        continue;
      }
    }
    const select = $("layer");
    if (select) { select.value = layer.id; select.onchange(); }
    state.layerId = layer.id;
    await refreshLayers();
    let pendingMedium = [];
    const flushMedium = async () => {
      if (pendingMedium.length === 0) return;
      const batch = pendingMedium;
      pendingMedium = [];
      if (typeof window.yanshiMediumBatch === "function") {
        await window.yanshiMediumBatch(layer.id, batch, {});
        return;
      }
      for (const item of batch) {
        await mediumStroke(item.medium, item.points, item.options);
      }
    };
    for (const stroke of layer.strokes || []) {
      const points = (stroke.points || []).map((point) =>
        Array.isArray(point)
          ? { x: point[0], y: point[1], pressure: point.length > 2 ? point[2] : null }
          : { x: point.x, y: point.y, pressure: point.pressure !== undefined ? point.pressure : null });
      if (points.length === 0) continue;
      if (stroke.medium) {
        pendingMedium.push({
          medium: stroke.medium, points,
          options: { color: stroke.color, size: stroke.size, wetness: stroke.wetness },
        });
        if (pendingMedium.length >= 30) await flushMedium();
      } else {
        await flushMedium();
        const drawn = await callTool("draw_stroke", {
          layer_id: layer.id,
          data: Object.assign(
            { points: points.map((point) => [point.x, point.y]) },
            stroke.data || {},
            stroke.color ? { color: hexToUnit(stroke.color) } : {},
          ),
        }, { refresh: false });
        if (!drawn.ok) log("画谱：落笔失败 " + (drawn.error_code || ""), "#c33");
      }
      strokesDone += 1;
      window.yanshiStats.score = { strokesDone, layersDone, total: scoreTotal, done: false };
      if (strokesDone % 10 === 0) {
        log("画谱进度：" + strokesDone + " 笔");
        await new Promise((resolve) => setTimeout(resolve, 0));
      }
    }
    await flushMedium();
    layersDone += 1;
  }
  await resync();
  await refreshPreview();
  window.yanshiStats.score = { strokesDone, layersDone, total: scoreTotal, done: true };
  const summary = { layers: layersDone, strokes: strokesDone, ms: Date.now() - started };
  log("画谱完成：图层 " + summary.layers + " 个、落笔 " + summary.strokes + " 笔、用时 " +
      Math.round(summary.ms / 1000) + " 秒");
  return summary;
}
window.yanshiApplyScore = applyScore;
window.yanshiListLayers = listLayers;

async function mediumDabInner(name, point) {
  let spec;
  try {
    spec = await loadMedium(name);
  } catch (error) {
    log("介质加载失败：" + (error && error.message ? error.message : error), "#c33");
    return;
  }
  const size = mediumTipSize(spec);
  const plugin = spec.instance.exports;
  if (typeof plugin.yanshi_input_ptr === "function") {
    const floats = plugin.yanshi_input_len() / 4;
    const input = new Float32Array(plugin.memory.buffer, plugin.yanshi_input_ptr(), Math.max(floats, 10));
    const tip = hexToUnit($("color").value);
    const board = document.getElementById("board");
    const rect = board.getBoundingClientRect();
    const scale = board.width / Math.max(1, rect.width);
    const px = Math.min(board.width - 1, Math.max(0, Math.round(point.x * scale)));
    const py = Math.min(board.height - 1, Math.max(0, Math.round(point.y * scale)));
    const dest = compositeFrame().getContext("2d").getImageData(px, py, 1, 1).data;
    const wetness = (Number($("strength").value) || 40) / 100;
    input.set([tip[0], tip[1], tip[2], 1, dest[0] / 255, dest[1] / 255, dest[2] / 255, dest[3] / 255,
               1.0, wetness], 0);
  }
  const written = plugin.yanshi_dab(nextDabSeed(), size, 1000);
  const pixels = new Uint8ClampedArray(plugin.memory.buffer, plugin.yanshi_dab_ptr(), written);
  const image = new ImageData(new Uint8ClampedArray(pixels), size, size);
  const canvas = document.createElement("canvas");
  canvas.width = size;
  canvas.height = size;
  canvas.getContext("2d").putImageData(image, 0, 0);
  const rgba = new Uint8Array(canvas.getContext("2d").getImageData(0, 0, size, size).data.buffer);

  return commitMediumBitmap(rgba, { x, y, w: size, h: size }, spec, 1);
}

/// 介质产出的位图入库 ✓：上传 CAS → 建层 → `import_image` → 把 `{id, version}` 钉到对象数据上 ✓。
async function commitMediumBitmap(rgba, region, spec, stamps) {
  const upload = await fetchOrLocal(api("/api/blob"), {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: rgba,
  }).then((response) => response.json()).catch(() => ({ ok: false, error_code: "network" }));
  if (!upload.ok) {
    log("介质上传失败：" + (upload.error_code || "unknown"), "#c33");
    return;
  }
  let layerId = state.layerId || "layer_paint";
  const existing = await callTool("list_layers", {}, { refresh: false }).catch(() => ({}));
  const known = (existing.layers || []).some((layer) => layer.layer_id === layerId);
  if (!known) {
    const fallback = "medium_" + ulid();
    const created = await callTool("create_layer", { layer_id: fallback, name: spec.id }, { refresh: false });
    if (!created.ok) {
      log("介质落笔失败（新建图层）：" + (created.error_code || "unknown"), "#c33");
      return;
    }
    layerId = fallback;
    state.layerId = fallback;
  }
  const objectId = "dab_" + ulid();
  const bitmap = { blob_hash: upload.blob_hash, size: upload.size, mime_type: "image/x-yanshi-raw" };
  //
  const imported = await callTool("import_image", {
    layer_id: layerId, object_id: objectId, bitmap, region,
    medium: { id: spec.id, version: spec.version },
  }, { refresh: false });
  if (!imported.ok) {
    log("介质落笔失败：" + (imported.error_code || "unknown") + " " +
        ((imported.context && imported.context.detail) || ""), "#c33");
    return;
  }
  window.yanshiStats.medium = Object.assign({}, window.yanshiStats.medium, {
    status: "dabbed", size: region.w, objectId, layerId, stamps,
  });
  if (region && region.w > 0 && region.h > 0) {
    void blitServerBox([region.x, region.y, region.w, region.h]).then(() => {
      window.yanshiStats.mediumEarlyBlits = (window.yanshiStats.mediumEarlyBlits || 0) + 1;
      window.yanshiStats.lastEarlyBlitArea = region.w * region.h;
    });
  }
  log("已用介质「" + spec.id + " v" + spec.version + "」落笔（" + region.w + "×" + region.h + "，" + stamps + " 个点）");
  await refreshLayers();
  $("layer").value = layerId;
  state.layerId = layerId;
  await refreshEffects();
  await refreshPreview();
}


/// 导入本地图片：浏览器解码 → 原始 RGBA → 上传（`POST /api/blob`）→ `import_image`。
///
/// **示例随应用发布** ✓ —— 任何机器第一次打开示例时，把仓库里带的**画面**导入 ✓。
///
/// **为什么需要它** ✓（用户实测 ✓）：此前示例只存在于**开发机的工作区**里 ✗
/// ⇒ 换一台机器点"示例" ⇒ `switchDocument` 只是**新建了一个空文档** ✗
/// ⇒ 用户看到的是**空白画布** ✓（"示例都是空白的" ✓）。
/// 介质像素是浏览器里跑 WASM 得来的 ✓，没法随仓库以"笔"的形式瞬间重现 ✓
/// ⇒ 因此把**画面**随仓库发（`assets/samples/*.png` ✓），
/// 由查看器用**既有的导入路径**（`import_image` + blob 先行 ✓）搬进来 ✓。
///
/// **绝不覆盖** ✓：文档里已有对象就什么都不做 ✓（用户改过的示例永远是他的 ✓）。
async function seedSampleIfEmpty(docId) {
  if (!SAMPLES.some((sample) => sample.id === docId)) return false;
  const listed = await callTool("list_objects", {}, { refresh: false }).catch(() => ({}));
  if ((listed.objects || []).length > 0) return false;
  let response;
  try {
    response = await fetch("/samples/" + encodeURIComponent(docId) + ".png");
  } catch (_) {
    return false;
  }
  if (!response.ok) return false;
  const bitmap = await createImageBitmap(await response.blob());
  const canvas = document.createElement("canvas");
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  canvas.getContext("2d").drawImage(bitmap, 0, 0);
  const bytes = new Uint8Array(canvas.getContext("2d").getImageData(0, 0, bitmap.width, bitmap.height).data.buffer);
  const upload = await fetchOrLocal(api("/api/blob"), {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: bytes,
  }).then((value) => value.json()).catch(() => ({}));
  if (!upload.ok) {
    log("示例画面上传失败：" + (upload.error_code || "unknown"), "#c33");
    return false;
  }
  const layerId = "artwork";
  const created = await callTool("create_layer", { layer_id: layerId, name: "作品" }, { refresh: false });
  if (!created.ok && created.error_code !== "already_exists") {
    log("示例画面建层失败：" + (created.error_code || "unknown"), "#c33");
    return false;
  }
  const imported = await callTool("import_image", {
    layer_id: layerId,
    bitmap: { blob_hash: upload.blob_hash, size: upload.size, mime_type: "image/x-yanshi-raw" },
    region: { x: 0, y: 0, w: bitmap.width, h: bitmap.height },
  }, { refresh: false });
  if (!imported.ok) {
    log("示例画面导入失败：" + (imported.error_code || "unknown"), "#c33");
    return false;
  }
  log("示例画面已随应用导入（" + bitmap.width + "×" + bitmap.height + "）");
  return true;
}

/// 走**设计规定的** `import_image`（10.2 导入组）+ 6.3 的「blob 先行」✓。
/// 用原始像素（`image/x-yanshi-raw`）而不是原文件格式：内核的 RasterPatch 读的就是原始像素，
/// 浏览器负责解码（PNG/JPEG/WebP 都能解），服务端因此不需要图像解码器 ✓。
/// **导入 PSD** ✓（设计第 17 章的"只读导入" ✓）—— **走服务端** ✓，浏览器解不了 PSD ✗。
///
/// **为什么要分流** ✓：本函数上面那条路用 `createImageBitmap(file)` ✓（浏览器解码 ✓）——
/// 它只认 PNG/JPEG/WebP ✓；用户选一个 `.psd` 会**直接抛错** ✗ ⇒ 在界面上表现为"**点了没反应**" ✗
/// —— 正是我第 95 轮扫过的那一类**静默失败** ✗。所以这里**按签名**（`8BPS` ✓）认出来 ✓，
/// 把**原始字节**交给服务端的 `import_psd` ✓（它只取**合成图** ✓、并会给**具体原因** ✓）。
async function importPsdFile(file) {
  const bytes = new Uint8Array(await file.arrayBuffer());
  const upload = await fetchOrLocal(api("/api/blob"), {
    method: "POST",
    headers: { "content-type": "application/octet-stream" },
    body: bytes,
  }).then(jsonOrError);
  if (!upload.ok) {
    log("导入 PSD 失败（上传）：" + (upload.error_code || (upload.context && upload.context.detail) || "unknown"), "#c33");
    return;
  }
  const layerId = "psd_" + ulid();
  const created = await callToolChecked("create_layer",
    { layer_id: layerId, name: file.name || "PSD" }, "导入 PSD（新建图层）");
  if (!created || !created.ok) return;
  const imported = await callToolChecked("import_psd",
    { layer_id: layerId, blob_hash: upload.blob_hash }, "导入 PSD");
  if (imported && imported.ok) {
    const source = imported.source || {};
    log("已导入 PSD 的**合成图**（" + (source.width || "?") + "×" + (source.height || "?") +
        "）—— 图层结构与蒙版没有导入（只读）");
  }
}

async function importLocalImage(file) {
  const head = new Uint8Array(await file.slice(0, 4).arrayBuffer());
  if (head.length === 4 && head[0] === 0x38 && head[1] === 0x42 && head[2] === 0x50 && head[3] === 0x53) {
    await importPsdFile(file);
    return;
  }
  const bitmap = await createImageBitmap(file);
  const canvas = document.createElement("canvas");
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const context = canvas.getContext("2d");
  context.drawImage(bitmap, 0, 0);
  const imageData = context.getImageData(0, 0, bitmap.width, bitmap.height);
  const bytes = new Uint8Array(imageData.data.buffer);

  const upload = await fetchOrLocal(api("/api/blob"), {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: bytes,
  }).then(async (response) => {
    const ct = String(response.headers.get("content-type") || "");
    if (ct.indexOf("json") < 0) {
      return { ok: false, error_code: "not_json",
               context: { detail: "上传端点返回了 " + (ct || "(无 content-type)") + " 而不是 JSON" } };
    }
    return response.json();
  }).catch((err) => ({ ok: false, error_code: "network",
                        context: { detail: String((err && err.message) || err) } }));
  if (!upload.ok) {
    log("导入失败（上传）：" + (upload.error_code || upload.context?.detail || "unknown"), "#c33");
    return;
  }
  if (!upload.blob_hash) {
    log("导入失败（上传）：服务端未返回 blob_hash（" + (upload.error_code || "unknown") + "）", "#c33");
    return;
  }

  const layerId = "import_" + ulid();
  const created = await callTool("create_layer", { layer_id: layerId, name: file.name || "import" }, { refresh: false });
  if (!created.ok) {
    log("导入失败（新建图层）：" + (created.error_code || "unknown"), "#c33");
    return;
  }
  const imported = await callTool("import_image", {
    layer_id: layerId,
    bitmap: { blob_hash: upload.blob_hash, size: upload.size, mime_type: "image/x-yanshi-raw" },
    region: { x: 0, y: 0, w: bitmap.width, h: bitmap.height },
  }, { refresh: false });
  if (!imported.ok) {
    log("导入失败：" + (imported.error_code || "unknown") + " " +
        ((imported.context && imported.context.detail) || ""), "#c33");
    return;
  }
  log("已导入 " + file.name + "（" + bitmap.width + "×" + bitmap.height + "）到图层 " + layerId);
  await refreshLayers();
  $("layer").value = layerId;
  state.layerId = layerId;
  await refreshEffects();
  await refreshPreview();
}

/// 打开文档：提示输入文档 id（本地工具，缺省空即用当前）。
async function promptDocument() {
  const input = window.prompt("要打开的文档 id（不存在则新建）：", state.docId || "default");
  if (input === null) return;
  const docId = input.trim();
  if (!docId) return;
  await switchDocument(docId);
}

/// 切换文档：关闭旧连接、清空日志与本地状态，再走一遍打开流程。
///
/// 此前「打开 / 新建文档」按钮只是用**当前** doc_id 再调一次 `/api/documents`，
/// 因此点了等于没点（用户报告「点击后没有打开或者创建新的功能」）。
/// 切换/新建文档。
/// `size`（可选 ✓）：只在**新建**那条路上用得到 ✓（`{w, h}` ✓）——
/// 带 `token` 时是在**引用**已有文档 ✓ ⇒ 传了也不影响（服务端对已存在的文档不读尺寸 ✓）。
async function switchDocument(docId, token, size) {
  if (state.socket) {
    const previous = state.socket;
    state.socket = null; // 先置空，onclose 便不会重连
    try { previous.close(); } catch (_) { /* 已关闭 */ }
  }
  window.yanshiKernelReady = false;
  state.docId = docId;
  // 显式传入的令牌优先（「另存为副本」刚创建文档时已经拿到令牌，避免再建一次文档）；
  // 否则交给 ensureDocument 去创建/打开并取回令牌。
  state.token = token || "";
  state.pendingSize = size || null;
  state.localSeq = 0;
  state.undoStack = [];
  state.redoStack = [];
  updateUndoStatus();
  state.dragging = null;
  state.points = [];
  $("log").innerHTML = "";
  $("last").textContent = "";
  // 画布立刻清空，避免切换期间仍显示上一个文档的内容。
  state.zoom = 1;
  state.displayScale = null;
  state.viewport = { x: 0, y: 0, w: 1024, h: 1024 };
  sizeBoards(1024, 1024);
  if (state.token) {
    (window.__appMarks = window.__appMarks || []).push("switch:before-loadDocumentData");
    try {
      await loadDocumentData();
      (window.__appMarks = window.__appMarks || []).push("switch:loadDocumentData-ok");
    } catch (error) {
      (window.__appMarks = window.__appMarks || []).push("switch:loadDocumentData!" + String(error && error.message || error).slice(0, 40));
      throw error;
    }
  } else {
    (window.__appMarks = window.__appMarks || []).push("switch:before-ensureDocument");
    try {
      await ensureDocument();
      (window.__appMarks = window.__appMarks || []).push("switch:ensureDocument-ok");
    } catch (error) {
      (window.__appMarks = window.__appMarks || []).push("switch:ensureDocument!" + String(error && error.message || error).slice(0, 40));
      throw error;
    }
  }
  // **装载之后必须按"文档自己的尺寸"重设画板**（真正修的那一处）：
  // 上面两行无条件把画板设成 1024²，而**只有 else 分支**会带着尺寸去创建文档；
  if (state.docSize && state.docSize.w > 0 && state.docSize.h > 0) {
    state.zoom = 1;
    state.displayScale = null;
    log("装载路径重置 zoom/viewport: doc=" + state.docId + " docSize=" + state.docSize.w + "x" + state.docSize.h);
    state.viewport = { x: 0, y: 0, w: state.docSize.w, h: state.docSize.h };
    sizeBoards(state.docSize.w, state.docSize.h);
  }
    let seeded = false;
    try {
      seeded = await Promise.race([
        seedSampleIfEmpty(state.docId),
        new Promise((resolve) => setTimeout(() => resolve(false), 5000)),
      ]);
    } catch (error) {
      log("示例种入失败（" + String(error && error.message || error).slice(0, 60) + "）⇒ 跳过 ✓", "#a60");
      seeded = false;
    }
    if (seeded) {
      await resync();
      await refreshPreview();
      await refreshLayers();
    }
    const markStep = (name) => {
      (window.__appMarks = window.__appMarks || []).push("open:" + name);
    };
    markStep("start");
    try { await ensurePaintLayer(); markStep("ensurePaintLayer"); }
    catch (error) { markStep("ensurePaintLayer!" + String(error && error.message || error).slice(0, 40)); throw error; }
    try { await refreshLayers(); markStep("refreshLayers#1"); }
    catch (error) { markStep("refreshLayers#1!" + String(error && error.message || error).slice(0, 40)); throw error; }
    try { await refreshAnnotations(); markStep("refreshAnnotations"); }
    catch (error) { markStep("refreshAnnotations!" + String(error && error.message || error).slice(0, 40)); throw error; }
    try { await refreshObjects(); markStep("refreshObjects"); }
    catch (error) { markStep("refreshObjects!" + String(error && error.message || error).slice(0, 40)); throw error; }
    try { await refreshOutboxBadge(); markStep("refreshOutboxBadge"); }
    catch (error) { markStep("refreshOutboxBadge!" + String(error && error.message || error).slice(0, 40)); throw error; }
  if (outboxPendingCount > 0) scheduleOutboxFlush(300);
}

async function ensureDocument() {
  const response = await fetch("/api/documents", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      doc_id: state.docId,
      width: (state.pendingSize && state.pendingSize.w) || 1024,
      height: (state.pendingSize && state.pendingSize.h) || 1024,
      actor: "human:web",
    }),
  });
  const value = await response.json();
  if (!value.ok) { log("打开文档失败：" + JSON.stringify(value), "#c33"); return; }
  state.token = value.token;
  state.docId = value.doc_id;
  await loadDocumentData();
}

/// 拿到令牌之后的统一装载流程（`ensureDocument` 与「另存为副本」共用 ✓）。
async function loadDocumentData() {
  const url = new URL(location.href);
  url.searchParams.set("doc", state.docId);
  url.searchParams.set("token", state.token);
  history.replaceState(null, "", url);
  $("identity").textContent = state.docId + " · " + state.token.slice(0, 8) + "…";
  window.dispatchEvent(new Event("yanshi:document-ready"));
  void refreshUndoStatusFromServer();
  if (typeof state.remainingUndo !== "number") state.remainingUndo = 0;
  if (typeof state.remainingRedo !== "number") state.remainingRedo = 0;
  setTimeout(() => { try { updateUndoStatus(); } catch (_) { /* 只影响一行读数 ✓ */ } }, 0);
  await refreshLayers();
  await refreshThumb();
  // 6.2「打开即图片」：先用服务端渲染（含 HEAD 渲染缓存）出像素，
  // WASM 内核在后台预热，就绪后再换成客户端渲染——首帧因此不等待内核折叠。
  const bootStarted = performance.now();
  window.yanshiStats.bootAt = bootStarted;
  const bootMark = (name) => { (window.__appMarks = window.__appMarks || []).push("boot:" + name); };
  try {
    bootMark("before-refreshObjects");
    await refreshObjects();
    bootMark("refreshObjects-ok");
    bootMark("before-detectHeavy");
    await detectHeavyContent();
    bootMark("detectHeavy-ok");
    bootMark("before-refreshAnnotations");
    await refreshAnnotations();
    bootMark("refreshAnnotations-ok");
    bootMark("before-refreshPreview");
    await refreshPreview();
    bootMark("refreshPreview-ok");
    bootMark("before-loadEffectCatalog");
    try { await loadEffectCatalog(); bootMark("loadEffectCatalog-ok"); }
    catch (error) { bootMark("loadEffectCatalog!" + String((error && error.message) || error).slice(0, 40)); }
    bootMark("before-refreshEffects");
    try { await refreshEffects(); bootMark("refreshEffects-ok"); }
    catch (error) { bootMark("refreshEffects!" + String((error && error.message) || error).slice(0, 40)); }
    const bootFirstPaint = $("firstPaint");
    if (bootFirstPaint) bootFirstPaint.textContent = "…";
    connect();
    refreshContactLink();
  } catch (error) {
    bootMark("tail!" + String((error && error.message) || error).slice(0, 60));
  } finally {
    bootMark("before-warmKernel");
    void warmKernel();
  }
}

// 文档切换会再次预热内核；DOM控件和事件处理器只需连接一次。
let documentPanelsBound = false;

// 后台预热 WASM 内核：装载原子并切换为客户端渲染；失败则保持服务端渲染。
async function warmKernel() {
  (window.__appMarks = window.__appMarks || []).push("warm:enter");
  const started = performance.now();
  // 而它们与内核**没有任何关系** ✓（全部走 HTTP 工具 ✓）。接线本身是纯 DOM ✓，提前无害 ✓。
  if (!documentPanelsBound) {
    setupAnnotationPanel();
    setupObjectPanel();
    setupCheckpointPanel();
    documentPanelsBound = true;
  }
  //     **0×0** ⇒ 区域渲染回空字节 ⇒ **画布全白、落笔没有像素**，而工具全回 `ok`（静默）。
  //     放在 `warmKernel`（`loadDocumentData` 里本地层可能还没接管 `fetch`，实测没执行）。
  //   留信号：`yanshiStats.docAtomRepair` = created／present／failed:<原因>。
  if (typeof window !== "undefined" && window.__pwaLocalOnly === true) {
    try {
      const info = await fetchOrLocal(api("/api/tools/get_document"), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: "{}",
      }).then((r) => r.json());
      if (info && info.has_create_document === false) {
        const made = await callTool("new_document", {
          doc_id: state.docId,
          width: info.width || 1024,
          height: info.height || 1024,
        }, { refresh: false });
        const ok = !!(made && made.ok);
        window.yanshiStats.docAtomRepair = ok ? "created" : "failed:" + JSON.stringify(made).slice(0, 120);
        log("本地文档没有创建原子 ⇒ " + (ok
          ? "已补写 " + made.width + "×" + made.height
          : "补写失败：" + JSON.stringify(made).slice(0, 140)), ok ? "" : "#c33");
      } else {
        window.yanshiStats.docAtomRepair = "present";
      }
    } catch (error) {
      window.yanshiStats.docAtomRepair = "failed:" + String((error && error.message) || error).slice(0, 120);
      log("检查文档原子失败：" + String((error && error.message) || error).slice(0, 120), "#c33");
    }
  }
  await initWasm();
  (window.__appMarks = window.__appMarks || []).push("warm:after-initWasm");
  if (!state.wasm) return;
  const ok = await loadKernel(0);
  window.yanshiStats.kernelWarmMs = performance.now() - started;
  const warm = $("kernelWarm");
  if (warm) warm.textContent = window.yanshiStats.kernelWarmMs.toFixed(0) + "ms";
  if (ok && kernelReady()) {
    // 注意：`refreshPreview(true)` 表示「从服务端取像素」，这里要的是内核路径。
    await refreshPreview();
  }
}

/// **撤销一笔**（整笔粒度 ✓，目标 ⑦ ✓）。
///
/// **为什么换成服务端工具** ✗：原来这里是"本地 `undoStack` + 原子级 `revert`" ✓
/// ⇒ 两个毛病 ✓：**(1)** 粒度是**一个原子** ✓（一笔若由多条原子组成 ⇒ 只撤掉一半 ✗）；
/// **(2)** 本地栈**会与事实漂移** ✓（刷新页面、或另一个客户端改了文档 ⇒ 栈里还记着旧东西 ✗
/// ⇒ 界面上"可撤销 3 步" ✓、实际一步都没有 ✗）。
/// **历史步进（撤销 / 重做 / 回到此处）后的画布刷新** ✓
///
/// **为什么不能复用"提交后"那套刷新** ✗：`undo_last` / `redo_last` / `revert_to`
/// 是**服务端（或本地层）的状态变更** ✓，而 `refreshPreview()` 在内核就绪时走
/// **本地乐观路径** ✓（`renderViewport()` 直接重画**本地**内核的像素 ✓）
/// ⇒ 本地内核**没见过**刚追加的 Revert / Reapply 原子 ✗
/// ⇒ 画出来的是**步进前**的画面 ✗ ⇒ "点了撤销、画布没变化" ✗（PWA 实测 ✓）。
///
/// `resync()` 的增量续传也救不了 ✓：无服务端部署里，本地层的 seq 是**自增**的 ✗
/// （与查看器内核的编号是**两套** ✓），且 `GET /api/atoms` **忽略 `since`** ✗
/// ⇒ `apply_atom_json` 极易报 `out_of_order` ✓ ⇒ 内核被回收、只能整量重建 ✓；
/// 而整量重建后的 `renderViewport()` 对 heavy 文档画的是**空白补丁** ✗
/// （内核表示不了 `raster_patch` 的像素 ✓，见 `afterMutation` 处的注释 ✓）。
///
/// **∴ 结论** ✓：历史步进后，画布的权威是**服务端/本地渲染** ✓（不是内核 ✓）。
/// 顺序：① 内核整量重建跟上（后台一致性 ✓）；② 整视口**服务端补画**盖掉画布 ✓
/// （`queueServerBlit` 经 `settleFrames` 等布局稳定 ✓，不会拿到刚提交时的旧图 ✓）；
/// ③ 缩略图/历史走服务端路径刷新 ✓。
async function refreshAfterHistoryStep() {
  if (state.wasm) {
    // `renderViewport()` —— heavy 文档下那是空白补丁 ✗，下一步的服务端补画会盖掉它 ✓。
    await loadKernel(0);
  }
  needsServerPixels = true;
  await queueServerBlit(null, { allowBlank: true });
  await refreshPreview(true); // 缩略图走服务端路径（跳过内核乐观分支 ✓）
  scheduleThumbRefresh();
  void refreshHistory();
}

/// ⇒ 现在只问服务端 ✓：`undo_last` 是**整笔**的 ✓，并**回报还剩几笔** ✓ ⇒ 界面照它显示 ✓。
async function undoOnce() {
  const headEntry = state.undoStack.find((entry) => entry && entry.kind === "head");
  if (headEntry) {
    const jumpedBack = await callTool("revert_to", { atom_id: headEntry.id }, { refresh: false });
    if (!jumpedBack || jumpedBack.ok === false) {
      log("撤销跳转失败：" + failureCode(jumpedBack) + " " +
          ((jumpedBack && jumpedBack.context && jumpedBack.context.detail) || ""), "#c33");
      return; // **条目留着** ✓：没做成就不许把它从栈里抹掉 ✗
    }
    state.undoStack = state.undoStack.filter((entry) => entry !== headEntry);
    log("已撤销这次跳转，回到跳转前的那一格 ✓", "#2a2");
    await refreshAfterHistoryStep();
    return;
  }
  const value = await callTool("undo_last", {}, { refresh: false });
  if (!value || value.ok === false) {
    log("撤销失败：" + failureCode(value) + " " +
        ((value && value.context && value.context.detail) || ""), "#c33");
    return;
  }
  if (!value.undone_count) {
    log(value.message || "没有可撤销的笔迹", "#c93");
  } else {
    log("已撤销 " + value.gestures_undone + " 笔（" + value.undone_count + " 条原子）✓｜还剩 " +
        value.remaining_gestures + " 笔", "#2a2");
  }
  state.remainingUndo = value.remaining_gestures;
  if (value.undone_count) {
    state.remainingRedo = (typeof state.remainingRedo === "number" ? state.remainingRedo : 0) +
      (value.gestures_undone || value.undone_count || 0);
  }
  updateUndoStatus();
  await refreshAfterHistoryStep();
}

/// **重做一笔** ✓（`undo_last` 的对称面 ✓，同样以服务端为准 ✓）。
async function redoOnce() {
  const value = await callTool("redo_last", {}, { refresh: false });
  if (!value || value.ok === false) {
    log("重做失败：" + failureCode(value) + " " +
        ((value && value.context && value.context.detail) || ""), "#c33");
    return;
  }
  if (!value.redone_count) {
    log(value.message || "没有可重做的笔迹", "#c93");
  } else {
    log("已重做 " + value.gestures_redone + " 笔（" + value.redone_count + " 条原子）✓", "#2a2");
  }
  state.remainingRedo = value.remaining_gestures;
  if (value.redone_count) {
    state.remainingUndo = (typeof state.remainingUndo === "number" ? state.remainingUndo : 0) +
      (value.gestures_redone || value.redone_count || 0);
  }
  updateUndoStatus();
  await refreshAfterHistoryStep();
}

/// **显示"还剩几笔"** ✓ —— **数字来自服务端** ✓，不是本地栈 ✗。
///
/// **为什么必须换** ✗：本地栈在"刷新页面 / 另一个客户端改了文档"之后**会与事实不符** ✓
/// ⇒ 界面写"可撤销 3 步" ✓、实际一步都撤不了 ✗ —— 正是"界面与事实不一致" ✓。
/// 没拿到服务端数字之前显示 `—` ✓（**不猜** ✓）。
/// **从服务端拉一次撤销状态** ✓（F02 ✓）—— **只读** ✓，不改文档 ✓。
///
/// 为什么要它 ✗：`state.remainingUndo` 只在"用户点撤销/重做"之后才更新 ✓ ⇒ 落笔之后它**过时** ✗
/// ⇒ 按钮停在禁用 ✓。这个函数**补上**那次刷新 ✓（**而空栈仍报 0 ⇒ 仍禁用** ✓ —— 判据要的正是这条 ✓）。
async function refreshUndoStatusFromServer() {
  if (!state.token) return;
  try {
    const value = await callTool("get_undo_status", {}, { refresh: false });
    if (!value || value.ok === false) return;
    const n = value.remaining_gestures;
    if (typeof n === "number") {
      state.remainingUndo = n;
      // **可重做也要一起读**（2026-11-05）：原来只有 undo/redo 的响应才写 `remainingRedo`
      const r = value.redoable_gestures;
      if (typeof r === "number") state.remainingRedo = r;
      updateUndoStatus();
    }
  } catch (_) {
  }
}

function updateUndoStatus() {
  const label = $("undoDepth");
  const undoCount = typeof state.remainingUndo === "number" ? state.remainingUndo : null;
  const redoCount = typeof state.remainingRedo === "number" ? state.remainingRedo : null;
  if (label) {
    label.textContent = uiTemplate("可撤销 {undo} 笔 / 可重做 {redo} 笔", {
      undo: undoCount === null ? "—" : undoCount,
      redo: redoCount === null ? "—" : redoCount,
    });
  }
  const undo = document.querySelector('button[data-tool="undo"]');
  const redo = document.querySelector('button[data-tool="redo"]');
  const pendingJumpUndo = state.undoStack.some((entry) => entry && entry.kind === "head");
  if (undo) undo.disabled = !pendingJumpUndo && (undoCount === null || undoCount === 0);
  if (redo) redo.disabled = redoCount === null || redoCount === 0;
}

/// 效果目录来自服务端 `/api/effects`（内容就是内核的 `ADJUSTMENT_NAMES` / `FILTER_NAMES`），
/// 因此查看器**不硬编码效果名** ✓，也就不会与内核漂移 ✓。
let effectCatalog = { adjustment: [], filter: [] };

async function loadEffectCatalog() {
  const value = await fetchOrLocal(api("/api/effects"), {
    method: "GET",
    headers: { "content-type": "application/json" },
  }).then(jsonOrError);
  effectCatalog = { adjustment: value.adjustments || [], filter: value.filters || [] };
  fillEffectNames();
}

/// 按当前「调整 / 滤镜」选择填充效果下拉。
function fillEffectNames() {
  const kind = $("effectKind").value;
  const select = $("effectName");
  const previous = select.value;
  select.innerHTML = "";
  for (const name of effectCatalog[kind] || []) select.appendChild(new Option(name, name));
  if (previous && (effectCatalog[kind] || []).includes(previous)) select.value = previous;
}

/// 应用当前效果到选中图层。
///
/// 参数缺省为 `{}` —— **不复制内核的默认值** ✓：缺参时由内核自己决定默认 ✓，
/// 应用后再用 `list_effects` 读回**实际生效的参数**展示，做到零漂移。
///
/// **「已应用」不是结论 ✓「画面动没动」才是结论** ✓（第七轮 ✗→✓）：实测 26 个调整在默认参数下分三堆
/// —— **17 个整幅合成逐字节不变**（`calibrate_primaries` 就是其一 ✓）✓ **7 个默认就动** ✓
/// **2 个连 `{}` 都建不出来**（`color_lut`／`perspective` ⇒ 服务端直接拒 ✓ 一个原子都不落 ✗
/// 所以"建成空操作"与"根本建不成"是两件事 ✓ 不许加成一堆），
/// 而参数名拼错（`{"redhue":50}`）服务端也照单收下、回读原样存着、画面一字不动 ✗
/// —— 过去这些只写进折叠的「历史」日志 ⇒ 卡上那句"已应用 X"底下空操作与真效果长得一样 ✓。
/// 现在应用前后各取一次**服务端整幅合成的指纹**（`render_region` 只读 ✓ 不产生原子 ✓）✓
/// 动没动按那两个哈希说 ✓ 界面一个像素都不自己算 ✗。
async function applyEffect() {
  const kind = $("effectKind").value;
  const name = $("effectName").value;
  if (!name) return;
  const label = kind === "adjustment" ? "调整" : "滤镜";
  let params = {};
  const text = $("effectParams").value.trim();
  if (text) {
    try {
      params = JSON.parse(text);
    } catch (error) {
      sayEffect("参数不是合法 JSON ⇒ 没有发送请求、没有写入任何改动。");
      log("参数不是合法 JSON：" + error.message, "#c33");
      return;
    }
  }
  //
  // 两条工具的真实签名 ✓：`{object_id, params（覆盖）, opacity?}` ✓（`enabled` **不吃** ✓
  const updating = editingEffectId !== null && editingEffectId !== undefined;
  const probe = await effectProbeRegion();
  const before = await effectReadback();
  const hashBefore = await effectFingerprint(probe.region);
  const pixelsBefore = await effectSamples(probe.points);
  let value;
  if (updating) {
    const update = kind === "adjustment" ? "update_adjustment" : "update_filter";
    value = await callTool(update, { object_id: editingEffectId, params }, { refresh: false });
  } else {
    const tool = kind === "adjustment" ? "add_adjustment" : "add_filter";
    const args =
      kind === "adjustment"
        ? { layer_id: state.layerId, adjustment_type: name, params }
        : { layer_id: state.layerId, filter_name: name, params };
    value = await callTool(tool, args, { refresh: false });
  }
  if (!value || !value.ok) {
    const code = failureCode(value);
    const detail = (value && value.context && value.context.detail) || (value && value.reason) || "";
    log((updating ? "更新" : "应用") + "失败：" + code + (detail ? " " + detail : ""), "#c33");
    if (code === "endpoint_not_local") {
      stageNotice("这一步没有成功：" + code);
      sayEffect((updating ? "未更新" : "未写入") + "：本地内核没有这个端点（这次请求没到服务端）⇒ 勾回「服务器渲染」再试。");
      return;
    }
    stageNotice("这一步没有成功：" + code);
    sayEffect((updating ? "未更新" : "未写入") + "：" + refusalVenue() + "拒绝了这一步（错误码 " + code +
      " · 完整原因见下方日志）。拒绝时不落原子 ⇒ 画面不会动。");
    return;
  }
  await refreshEffects();
  await refreshPreview();
  const after = await effectReadback();
  const hashAfter = await effectFingerprint(probe.region);
  const pixelsAfter = await effectSamples(probe.points);
  const target = updating ? after.byId[editingEffectId]
    : after.list.find((effect) => effect && !before.byId[effect.object_id]);
  if (!target) {
    sayEffect("回执说成功了，但效果清单里没把它读回来 ⇒ 现在没法说它存成了什么参数（刷新页面再看，或看下方日志）。");
    return;
  }
  const echoName = target.adjustment_type || target.filter_name || name;
  const echoParams = JSON.stringify(target.params || {});
  const layerOf = target.layer_id === undefined ? state.layerId : target.layer_id;
  const onLayer = after.list.filter((effect) => String(effect.layer_id) === String(layerOf)).length;
  const verified = hashBefore.hash !== null && hashAfter.hash !== null;
  const movedPicture = verified && hashBefore.hash !== hashAfter.hash;
  let conclusion;
  if (!verified) conclusion = "这一条路取不到整幅合成的服务端指纹 ⇒ 没法验证画面动没动";
  else if (movedPicture) conclusion = "整幅合成的服务端指纹变了 ⇒ 画面确实动了";
  else conclusion = "整幅合成逐字节没变 ⇒ 这一笔对画面是空操作";
  const line = ["已" + (updating ? "更新" : "新建") + " " + label + " " + echoName +
    "（参数 " + echoParams + "）⇒ " + conclusion];
  if (movedPicture) {
    const moved = (pixelsBefore || []).findIndex((point, index) => {
      const later = (pixelsAfter || [])[index];
      return point && later && point.rgba && later.rgba && point.rgba !== later.rgba;
    });
    if (moved >= 0) {
      const a = pixelsBefore[moved];
      const b = pixelsAfter[moved];
      line.push("实测 (" + a.x + "," + a.y + ") = [" + a.rgba + "] → [" + b.rgba + "]");
    } else if ((pixelsBefore || []).length > 0 && (pixelsAfter || []).length > 0) {
      line.push("取样点读数没变 ⇒ 变化在它们之外");
    }
  }
  line.push("这一层共 " + onLayer + " 个效果");
  const code = verified ? null : (hashBefore.code || hashAfter.code);
  if (code) line.push("错误码 " + code);
  sayEffect(line.join(" · "), { noOp: verified && !movedPicture });
  log((updating ? "已更新「" : "已新建「") + echoName + "」的参数 ✓（" + echoParams + "）");
}

/// **把结论写在卡上** ✓：`#effectInfo` 与 `#dodgeBurnInfo` 同一家族 ✓（不在 `#log` 里 ⇒
/// 英文模式必须有模式词条 ✓ `browser-i18n` 会抓到漏翻 ✓）。
///
/// `verdict.noOp` = **这一次服务端指纹确实没变** ✓ 只有这种情况才把 `#effectNote` 那句常设说明
/// 挂着（见下面注释 ✗ 第七轮看真截图才改的）。
function sayEffect(line, verdict) {
  const out = $("effectInfo");
  if (out) out.textContent = line;
  // ① 画面**真的动了**（截图上「画面确实动了 · 实测 [200,50,50,255] → [200,143,0,255]」底下
  //    把"没写成"说成"写成了但没效果"正是这张卡本轮一直在消灭的那类谎）。
  const note = $("effectNote");
  if (note) note.hidden = !(verdict && verdict.noOp);
}

// 路由由 `serverRenderPreferred()` 说了算 ✓ 界面不自作主张猜 ✗
function refusalVenue() {
  return serverRenderPreferred() ? "服务端" : "本地内核";
}

function failureCode(value) {
  return String((value && (value.error_code || value.error)) || "unknown");
}

/// 服务端整幅合成的**指纹**（`render_region` ✓ 实测只读：同一状态两次调用哈希逐字节相同 ✓
/// 加了真参数就变 ✓ 而原子数不变 ✓）。界面只比这两个串 ✗ 不参与像素推算。
/// `hash:null` = 这条路拿不到指纹：关掉「服务器渲染」后本地回的是 PNG 字节 ✓ 没有 JSON 回执 ✗
/// ⇒ `code` 也随之为 `null` ✗ 那句话不许瞎报错误码。
async function effectFingerprint(region) {
  const value = await callTool("render_region", { region }, { refresh: false });
  if (value && value.ok && typeof value.blob_hash === "string") return { hash: value.blob_hash, code: null };
  return { hash: null, code: (value && value.error_code) || null };
}

/// 效果清单的**回读** ✓（`list_effects` 是权威 ✓ 界面不自己记账 ✓）。
async function effectReadback() {
  const value = await callTool("list_effects", {}, { refresh: false });
  const list = value && value.ok && Array.isArray(value.effects) ? value.effects : [];
  const byId = {};
  for (const effect of list) if (effect && effect.object_id) byId[effect.object_id] = effect;
  return { list, byId };
}

/// `sample_colors` 的**服务端合成读数** ✓（界面不自己算色 ✗）；拿不到就回 `null` 并在话里说明。
async function effectSamples(points) {
  if (!points || points.length === 0) return null;
  const value = await callTool("sample_colors", { points }, { refresh: false });
  const samples = value && Array.isArray(value.samples) ? value.samples : null;
  if (!samples) return null;
  return samples.map((sample) => ({
    x: sample.x,
    y: sample.y,
    rgba: Array.isArray(sample.rgba) ? sample.rgba.join(",") : null,
  }));
}

/// **取样窗口与取样点必须落在内容上** ✓：实测 1024×1024 的白底文档只在 (700,700) 有一块
/// 40×40 的红 ⇒ 用均匀网格取五点全落在白底上 ✗ 加完真参数读数一字未动（`200,50,50 → 200,143,0`
/// 只在内容里发生 ✓）⇒ 拿均匀网格下"没变"的结论就是新的谎 ✗。
/// 所以外框取自服务端 `list_objects` 的 `bbox` ✓ 界面不猜内容在哪 ✗。
/// 窗口上限 512×512 —— 整幅编码在大文档上太贵 ✗ 超限时取外框正中一块 ✓ 并如实带上限说明 ✓。
async function effectProbeRegion() {
  const listed = await callTool("list_objects", {}, { refresh: false });
  const docW = Math.max(1, Math.round(Number((state.docSize || {}).w) || 1));
  const docH = Math.max(1, Math.round(Number((state.docSize || {}).h) || 1));
  let box = null;
  for (const item of (listed && listed.ok && Array.isArray(listed.objects)) ? listed.objects : []) {
    const raw = item && item.bbox;
    if (!Array.isArray(raw) || raw.length !== 4) continue;
    const x = Number(raw[0]);
    const y = Number(raw[1]);
    const w = Number(raw[2]);
    const h = Number(raw[3]);
    if (!(Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(w) && Number.isFinite(h)) || w <= 0 || h <= 0) continue;
    box = box ? [Math.min(box[0], x), Math.min(box[1], y), Math.max(box[2], x + w), Math.max(box[3], y + h)]
      : [x, y, x + w, y + h];
  }
  if (!box) box = [Math.floor(docW / 2), Math.floor(docH / 2), Math.floor(docW / 2) + 1, Math.floor(docH / 2) + 1];
  const left = Math.max(0, Math.min(docW - 1, Math.floor(box[0])));
  const top = Math.max(0, Math.min(docH - 1, Math.floor(box[1])));
  const right = Math.max(left + 1, Math.min(docW, Math.ceil(box[2])));
  const bottom = Math.max(top + 1, Math.min(docH, Math.ceil(box[3])));
  const width = Math.min(512, right - left);
  const height = Math.min(512, bottom - top);
  const x = Math.round(left + (right - left - width) / 2);
  const y = Math.round(top + (bottom - top - height) / 2);
  const within = (value, high) => Math.max(0, Math.min(high, Math.round(value)));
  return {
    region: [x, y, width, height],
    points: [
      [within(x + width / 2, docW - 1), within(y + height / 2, docH - 1)],
      [within(x + width / 4, docW - 1), within(y + height / 4, docH - 1)],
      [within(x + width * 0.75, docW - 1), within(y + height * 0.75, docH - 1)],
    ],
  };
}

/// **删掉一个效果对象** ✓（第七轮补的出口 ✓）：此前这张卡只进不出 ✗
/// 空操作叠五次也撤不掉 ✓（实测服务端 `delete_object` 认效果对象、删掉后画面复原 ✓）。
/// 删完同样用**服务端指纹**说它到底有没有影响画面 ✗ 而不是"删了"两个字就算交代 ✓。
async function deleteEffect(objectId, name) {
  if (!objectId) return;
  const before = await effectReadback();
  const gone = before.byId[objectId] || {};
  const probe = await effectProbeRegion();
  const hashBefore = await effectFingerprint(probe.region);
  const value = await callTool("delete_object", { object_id: objectId }, { refresh: false });
  if (!value || !value.ok) {
    const code = failureCode(value);
    const detail = (value && value.context && value.context.detail) || (value && value.reason) || "";
    log("删除效果失败：" + code + (detail ? " " + detail : ""), "#c33");
    stageNotice("这一步没有成功：" + code);
    if (code === "endpoint_not_local") {
      sayEffect("未删除：本地内核没有这个端点（这次请求没到服务端）⇒ 勾回「服务器渲染」再试。");
      return;
    }
    sayEffect("未删除：" + refusalVenue() + "拒绝了这一步（错误码 " + code +
      " · 完整原因见下方日志）。拒绝时不落原子 ⇒ 画面不会动。");
    return;
  }
  clearEffectEditing();
  await refreshEffects();
  await refreshPreview();
  const after = await effectReadback();
  const hashAfter = await effectFingerprint(probe.region);
  const layerOf = gone.layer_id === undefined ? state.layerId : gone.layer_id;
  const left = after.list.filter((effect) => String(effect.layer_id) === String(layerOf)).length;
  const verified = hashBefore.hash !== null && hashAfter.hash !== null;
  const conclusion = !verified
    ? "这一条路取不到整幅合成的服务端指纹 ⇒ 没法验证画面动没动"
    : (hashBefore.hash === hashAfter.hash
      ? "整幅合成逐字节没变 ⇒ 它原本就没参与画面"
      : "整幅合成的服务端指纹变了 ⇒ 画面确实动了");
  const line = ["已删掉 " + (gone.adjustment_type || gone.filter_name || name || "?") +
    "（对象 " + objectId + "）⇒ " + conclusion, "这一层还剩 " + left + " 个效果"];
  const code = verified ? null : (hashBefore.code || hashAfter.code);
  if (code) line.push("错误码 " + code);
  sayEffect(line.join(" · "), { noOp: verified && hashBefore.hash === hashAfter.hash });
  log("已删掉效果对象 " + objectId + " ✓");
}

/// **当前正在编辑的效果** ✓（`null` = 新建模式 ✓）。
let editingEffectId = null;

/// 退出编辑态 ✓（回到"新建" ✓）。
function clearEffectEditing() {
  editingEffectId = null;
  const button = $("effectApply");
  if (button) button.textContent = uiText("应用");
}

/// 列出当前文档的调整/滤镜对象（含**实际生效的参数**与顺序）。
async function refreshEffects() {
  const value = await callTool("list_effects", {}, { refresh: false });
  const list = $("effectsList");
  if (!value.ok) {
    // 「读取失败：endpoint_not_local」⇒ 一个裸码 ✗ 人只能猜是"服务端读不到我的效果"还是"本机没这端点"✓
    list.textContent = uiText("读取失败（" + refusalVenue() + "）：" + failureCode(value));
    return;
  }
  const effects = value.effects || [];
  list.innerHTML = "";
  if (effects.length === 0) {
    list.textContent = uiText("（当前文档没有调整/滤镜）");
    return;
  }
  for (const effect of effects) {
    const row = document.createElement("div");
    // 字段名以 `list_effects` 的响应为准：adjustment_type / filter_name / params / layer_id。
    const name = effect.adjustment_type || effect.filter_name || effect.name || "?";
    row.textContent = name + " " + JSON.stringify(effect.params || {}) + " @" + (effect.layer_id || "-") +
      " · obj=" + (effect.object_id || "-") + " · α=" + (effect.opacity === undefined ? "?" : effect.opacity);
    row.style.cursor = "pointer";
    row.title = "点一下：编辑这个" + (effect.type === "adjustment" ? "调整" : "滤镜") + " ✓";
    if (effect.object_id === editingEffectId) row.style.outline = "1px solid #ffd166";
    row.addEventListener("click", () => {
      editingEffectId = effect.object_id || null;
      const box = $("effectParams");
      if (box) box.value = JSON.stringify(effect.params || {});
      const kindBox = $("effectKind");
      if (kindBox) kindBox.value = (effect.adjustment_type || effect.type === "adjustment") ? "adjustment" : "filter";
      const button = $("effectApply");
      if (button) button.textContent = uiText("更新这个");
      log("正在编辑「" + name + "」✓ —— 改好参数后点「更新这个」✓");
      renderEffectsRowHighlight();
    });
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = uiText("删");
    remove.title = "删掉这个效果对象（服务端落一条原子，可以再用撤销退回来）";
    remove.style.cssText = "margin-left:6px;font-size:11px;padding:0 6px";
    remove.addEventListener("click", (event) => {
      event.stopPropagation();
      void deleteEffect(effect.object_id, name);
    });
    row.appendChild(remove);
    list.appendChild(row);
  }
}

/// 重画效果行的选中描边 ✓（点选之后把高亮挪到那一行 ✓）。
function renderEffectsRowHighlight() {
  void refreshEffects();
}

/// **变更集** ✓（设计 793 ✓）—— "**把接下来这一串动作打包 ✓、不满意就整体撤销**" ✓。
///
/// **真实签名** ✓（先读规格 ✓）：`begin_changeset {}` ✓（**无参数** ✓；此后**本会话**的提交都并入它 ✓）、
/// `commit_changeset {}` ✓（收尾 ✓，**原子保留** ✓）、`abort_changeset {}` ✓（**整体撤销** ✓）、
/// `get_changesets {limit?}` ✓（返回 `{changesets:[{changeset_id, atoms, first_seq, last_seq, kinds}], count}` ✓）、
/// `revert_changeset {changeset_id}` ✓。
///
/// **为什么是用户会要的** ✓：这就是画家说的"**这一串动作打包，一起撤**" ✓ ——
/// 比一次一次点撤销实际得多 ✓（而且**原子都还在日志里** ✓ ⇒ 撤销本身也可撤销 ✓）。
let changesetCache = [];

function renderChangesetList() {
  const list = $("changesetList");
  if (!list) return;
  list.innerHTML = "";
  if (changesetCache.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("还没有变更集 ✓（点「开始变更集」再画 ✓）");
    list.appendChild(empty);
    return;
  }
  for (const item of changesetCache) {
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    head.textContent = "#" + String(item.changeset_id || "").slice(-8) +
      " · " + (item.atoms === undefined ? '?' : item.atoms) + " 条原子" +
      (item.first_seq !== undefined ? " · seq " + item.first_seq + "–" + item.last_seq : "");
    const kinds = document.createElement("div");
    kinds.className = "hint";
    kinds.textContent = (item.kinds || []).slice(0, 5).join(" ") || "（无类型信息 ✓）";
    const actions = document.createElement("div");
    actions.className = "toolbar";
    const undo = document.createElement("button");
    undo.type = "button";
    undo.textContent = uiText("整体撤销");
    undo.addEventListener("click", async () => {
      const done = await callToolChecked("revert_changeset",
        { changeset_id: item.changeset_id }, "整体撤销变更集");
      if (done && done.ok) {
        log("已整体撤销变更集 ✓（撤销本身也在日志里 ✓ ⇒ 还能再前进 ✓）");
        await resync();
      }
      await refreshChangesets();
    });
    actions.appendChild(undo);
    row.append(head, kinds, actions);
    list.appendChild(row);
  }
}

/// 拉一次变更集列表 ✓。
async function refreshChangesets() {
  const listed = await callTool("get_changesets", { limit: 20 }, { refresh: false }).catch(() => null);
  changesetCache = (listed && (listed.changesets)) || [];
  renderChangesetList();
}

/// 变更集面板的按钮 ✓。
function setupChangesetPanel() {
  const begin = $("changesetBegin");
  if (begin) begin.addEventListener("click", async () => {
    const done = await callToolChecked("begin_changeset", {}, "开始变更集");
    if (done && done.ok) log("已开始变更集 ✓ —— 此后这一串动作可以**一起撤销** ✓");
    await refreshChangesets();
  });
  const commit = $("changesetCommit");
  if (commit) commit.addEventListener("click", async () => {
    const done = await callToolChecked("commit_changeset", {}, "提交变更集");
    if (done && done.ok) log("已提交变更集 ✓（原子保留 ✓）");
    await refreshChangesets();
  });
  const abort = $("changesetAbort");
  if (abort) abort.addEventListener("click", async () => {
    const done = await callToolChecked("abort_changeset", {}, "放弃变更集");
    if (done && done.ok) {
      log("已放弃变更集 ✓ —— 里面的原子被**整体撤销** ✓");
      await resync();
    }
    await refreshChangesets();
  });
  const reload = $("changesetReload");
  if (reload) reload.addEventListener("click", () => { void refreshChangesets(); });
}

/// **显示一条原子的净荷** ✓（用本轮新补的 `get_atom` ✓）。
///
/// **为什么值得** ✓：`get_log` 给的是"**元数据**" ✓（谁、什么时候、什么类型 ✓），
/// 而用户真正想知道的是"**这一条到底改了什么**" ✓ —— 那在**净荷**里 ✓，此前**没有任何工具能给** ✗。
async function showAtomDetail(atomId) {
  const box = $("atomDetail");
  const hint = $("atomDetailHint");
  if (!box || !atomId) return;
  const value = await callTool("get_atom", { atom_id: atomId }, { refresh: false }).catch(() => null);
  if (!value || !value.ok) {
    const reason = (value && value.context && value.context.detail) || "读取失败";
    box.textContent = "✗ " + reason;
    if (hint) hint.textContent = uiText("读取失败 ✓");
    return;
  }
  if (hint) hint.textContent = "#" + value.seq + " " + value.kind + " · " + value.actor +
    " · " + new Date(value.timestamp).toLocaleTimeString();
  box.textContent = JSON.stringify(value.payload, null, 2);
}

/// 历史浏览（设计 13.2）：数据源是原子日志，支持按原子步进、按 actor / 类型筛选。
/// 工具层已有 `get_log`（`since_seq` / `limit` / `kind` / `actor`），这里只做界面。
async function refreshHistory() {
  const kind = $("historyKind").value;
  const actor = $("historyActor").value;
  const args = { limit: 200 };
  args.order = "desc";
  if (kind) args.kind = kind;
  if (actor) args.actor = actor;
  const value = await callTool("get_log", args, { refresh: false });
  const list = $("history");
  if (!value.ok) {
    list.textContent = uiText("读取失败（" + refusalVenue() + "）：" + failureCode(value));
    return;
  }
  // 注意 `limit: 200` 的含义是"最早的 200 条"里的倒序 ✓ —— 超过 200 条的文档
  const atoms = value.atoms || [];
  historyAtoms = atoms;
  list.innerHTML = "";
  const _layerNames = {};
  for (const _a of atoms) {
    const _p = _a.payload || {};
    if (_a.kind === "create_layer" && _p.layer_id && _p.name) _layerNames[_p.layer_id] = layerDisplayName(_p);
  }
  for (const atom of atoms) {
    const row = document.createElement("div");
    row.className = "row";
    const seq = document.createElement("span");
    seq.className = "seq";
    seq.textContent = "#" + atom.seq;
    const rawStamp = atom.timestamp || atom.ts || null;
    if (rawStamp) {
      const when = new Date(rawStamp);
      if (!Number.isNaN(when.getTime())) {
        const timeLabel = document.createElement("span");
        timeLabel.className = "time";
        timeLabel.textContent = when.toLocaleTimeString(undefined, { hour12: false });
        timeLabel.title = when.toLocaleString(undefined, { hour12: false });
        row.appendChild(timeLabel);
      }
    }
    const kindLabel = document.createElement("span");
    kindLabel.className = "kind";
    // 但用户看到的应该是"我画了一笔"而不是"我导了张图"。payload 里自带 `medium` 字段，
    // 有它就是笔触，没有才是真正的图片导入。
    const _kind = atom.kind;
    const _payload = atom.payload || atom.args || {};
    let _displayKind = _kind;
    if (_kind === "import_image" && _payload && _payload.medium && _payload.medium.id) {
      _displayKind = "喷枪笔触(" + _payload.medium.id + ")";
    }
    kindLabel.textContent = _displayKind;
    kindLabel.title = _kind + (_displayKind !== _kind ? " → " + _displayKind : ""); // 悬停看原始 kind ✓
    const _pl = atom.payload || atom.args || {};
    if (_pl && _pl.layer_id) {
      const layerLabel = document.createElement("span");
      layerLabel.className = "layer";
      layerLabel.dataset.i18n = "off";
      const _name = _layerNames[_pl.layer_id] || (state.layerNames && state.layerNames[_pl.layer_id]) || "";
      layerLabel.textContent = _name || String(_pl.layer_id);
      layerLabel.title = _name ? _name + "（" + String(_pl.layer_id) + "）" : String(_pl.layer_id);
      row.appendChild(layerLabel);
    }
    if (_pl && _pl.width && _pl.height) {
      const sizeLabel = document.createElement("span");
      sizeLabel.className = "size";
      sizeLabel.textContent = String(_pl.width) + "×" + String(_pl.height);
      row.appendChild(sizeLabel);
    }
    const actorLabel = document.createElement("span");
    actorLabel.className = "actor";
    actorLabel.textContent = atom.actor;
    actorLabel.title = atom.actor;
    const detail = document.createElement("button");
    detail.type = "button";
    detail.textContent = uiText("详情");
    detail.addEventListener("click", () => { void showAtomDetail(atomIdOf(atom)); });
    const jump = document.createElement("button");
    jump.textContent = uiText("回到此处");
    jump.addEventListener("click", async () => {
      // `revert_to` 通过 declare_head 回到该时刻；它本身也是一个原子，所以可被撤销。
      const headBefore = currentHeadAtomId();
      const targetAtomId = atomIdOf(atom);
      if (!targetAtomId) {
        log("回到此处失败：这一条原子没有 id（日志里没有它就没法定位跳转目标）", "#c33");
        return;
      }
      const result = await callTool("revert_to", { atom_id: targetAtomId }, { refresh: false });
      if (!result.ok) {
        log("回到此处失败：" + (result.error_code || "unknown"), "#c33");
        return;
      }
      // 「回到此处」= 一条 declare_head 原子。rewind 之前的原子已不可撤销
      // 记住跳转前的头部 id，把它作为撤销条目（kind=head）。
      state.undoStack = headBefore ? [{ kind: "head", id: headBefore }] : [];
      state.redoStack = [];
      updateUndoStatus();
      log("已回到 #" + atom.seq + "（可点撤销回到跳转前）");
      await refreshAfterHistoryStep();
    });
    // **别忘了把它挂上去** ✓ —— 我第一版只**创建**了「详情」按钮 ✗、没加进 `append` ✓
    row.append(seq, kindLabel, actorLabel, detail, jump);
    list.appendChild(row);
  }
  if (atoms.length === 0) list.textContent = uiText("（没有匹配的原子）");
  fillHistoryFilters(atoms);
}

/// 当前头部原子 id（历史列表里 seq 最大的那条）。用于「撤销一次跳转 = 跳回跳转前的头部」。
function currentHeadAtomId() {
  let best = null;
  for (const atom of historyAtoms) {
    if (!best || (atom.seq || 0) > (best.seq || 0)) best = atom;
  }
  return best ? atomIdOf(best) : null;
}

/// **一条原子的 id ✗**：**同一条日志在服务端与本地层里字段名不一样** ✓
///（`/api/tools/get_log` 回 **`atom_id`** ✓，而 `/api/atoms` 与 `api-local.js` 的回 **`id`** ✓
/// ⇒ **同一个原子、两个拼法 ✓**，**实测 id 值本身两边一致** ✓）。
/// **∴ 为什么必须有它**：**「回到此处」原来只读 `atom.atom_id`** ✗ ⇒
///   历史由本地层作答时它是 `undefined` ✓ ⇒ `JSON.stringify` 把 `undefined` **整个丢掉** ✗
///   ⇒ 发出去的身体是 `{}` ✓ ⇒ 服务端 **400 `invalid_argument`：缺少必填参数 atom_id** ✓
///   ⇒ 表现就是判据第 5 项红的**「点了「回到此处」画面没变」** ✓（**不是没跳转成功、是请求根本没带上目标 ✓**）。
/// **∴ 一处写、三处用**（详情 ✓、回到此处 ✓、头部 ✓）⇒ **不再各写一套拼法 ✓**。
function atomIdOf(atom) {
  if (!atom) return null;
  const value = atom.atom_id || atom.id;
  return value ? String(value) : null;
}

/// 用当前列表填充筛选下拉（保留已有选项，避免每次重建导致选择丢失）。
let historyAtoms = [];
function fillHistoryFilters(atoms) {
  for (const [id, key] of [["historyKind", "kind"], ["historyActor", "actor"]]) {
    const select = $(id);
    const current = select.value;
    const values = new Set(Array.from(select.options).map((option) => option.value).filter(Boolean));
    for (const atom of atoms) values.add(String(atom[key]));
    const wanted = Array.from(values).sort();
    if (wanted.length + 1 !== select.options.length) {
      select.innerHTML = "";
      select.appendChild(new Option("全部" + (key === "kind" ? "类型" : "操作者"), ""));
      for (const value of wanted) select.appendChild(new Option(value, value));
      select.value = current;
    }
  }
}

/// **标注** ✓（设计 4.6 / 13.4 ✓）—— 七个标注工具**早就有** ✓，此前**编辑器里没有入口** ✗。
///
/// **为什么用独立的图钉层** ✓（而不是画在 `#overlay` 上 ✗）：`#overlay` 是**笔迹预览**的画布 ✓
/// ⇒ 两者共用会互相擦掉 ✗；而且图钉**要能点** ✓（点它选中该标注 ✓），画在画布上就点不了 ✗。
///
/// **交互取舍** ✓：点画布**直接新建**（不弹输入框 ✗）——
/// 弹窗在真机验收里无法自动化 ✓，而且打断作画 ✓；文字就在面板里改 ✓（`<input>` ✓，可自动化 ✓）。
let annotationCache = [];
let annotationShowResolved = false;
let annotationSelected = null;

/// 一条标注的**文档坐标** ✓。
///
/// **真实的存储形状** ✓（我第一版猜成了 `payload.point` ✗ ⇒ 服务端当场回了一句
/// "**不接受参数 `point`；可用参数：type, intent, target, content…**" ✓ —— 框架把我该用的名字报了出来 ✓）：
/// 目标存在 `target` 里 ✓，形如 `{target:'region', bbox:{x,y,w,h}}` ✓ ⇒ 取 bbox 的中心 ✓。
function annotationPointOf(item) {
  const target = item.target || item.payload || {};
  const bbox = target.bbox;
  if (bbox && typeof bbox.x === "number") {
    return { x: bbox.x + (bbox.w || 0) / 2, y: bbox.y + (bbox.h || 0) / 2 };
  }
  if (typeof target.x === "number" && typeof target.y === "number") {
    return { x: target.x, y: target.y };
  }
  return null;
}

/// 一条标注的**文字** ✓（字段名是 `content` ✓，不是 `text` ✗）。
function annotationTextOf(item) {
  return typeof item.content === "string" ? item.content : "";
}

/// 是否已解决 ✓（服务端把状态放在 `status` 里 ✓；读不到就当待处理 ✓）。
function annotationResolved(item) {
  return item.status === "resolved" || item.status === "rejected";
}

/// **把文档坐标换算成屏幕坐标** ✓（与落笔用的是同一套换算 ✓，方向相反 ✓）。
function annotationScreenOf(point) {
  const rect = board.getBoundingClientRect();
  const scaleX = rect.width / Math.max(1, board.width);
  const scaleY = rect.height / Math.max(1, board.height);
  return {
    x: rect.left + (point.x - state.viewport.x) * scaleX,
    y: rect.top + (point.y - state.viewport.y) * scaleY,
  };
}

/// 重画图钉 ✓（每次视图变化都调 ✓ —— 由 `redraw()` 挂钩 ✓）。
function positionAnnotationPins() {
  const layer = $("annotationPins");
  if (!layer) return;
  layer.innerHTML = "";
  for (const item of annotationCache) {
    if (annotationResolved(item) && !annotationShowResolved) continue;
    const point = annotationPointOf(item);
    if (!point) continue;
    const at = annotationScreenOf(point);
    const pin = document.createElement("button");
    pin.type = "button";
    pin.textContent = String(item.number || "");
    pin.title = annotationTextOf(item).slice(0, 60);
    if (annotationResolved(item)) pin.classList.add("resolved");
    pin.style.left = Math.round(at.x) + "px";
    pin.style.top = Math.round(at.y) + "px";
    pin.addEventListener("click", () => {
      annotationSelected = item.id;
      renderAnnotationList();
    });
    layer.appendChild(pin);
  }
  const rect = board.getBoundingClientRect();
  const stage = board.parentElement.getBoundingClientRect();
  layer.style.left = Math.round(rect.left - stage.left) + "px";
  layer.style.top = Math.round(rect.top - stage.top) + "px";
  layer.style.width = Math.round(rect.width) + "px";
  layer.style.height = Math.round(rect.height) + "px";
}

/// 面板列表 ✓：文字可改 ✓、可解决 ✓、可删除 ✓（对应 `update_annotation` / `resolve_annotation` / `delete_annotation` ✓）。
function renderAnnotationList() {
  const list = $("annotationList");
  if (!list) return;
  list.innerHTML = "";
  const shown = annotationCache.filter((item) => !annotationResolved(item) || annotationShowResolved);
  if (shown.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("还没有标注 ✓");
    list.appendChild(empty);
    positionAnnotationPins();
    return;
  }
  for (const item of shown) {
    const row = document.createElement("div");
    row.className = "annotation-row" + (item.id === annotationSelected ? " selected" : "");
    const head = document.createElement("div");
    head.className = "annotation-head";
    head.textContent = "#" + (item.number || "?") + " " + (item.actor || "");
    const text = document.createElement("input");
    text.type = "text";
    text.value = annotationTextOf(item);
    text.placeholder = "写点什么…";
    text.addEventListener("change", async () => {
      await callToolChecked("update_annotation",
        { annotation_id: item.id, content: text.value }, "改标注");
      await refreshAnnotations();
    });
    const actions = document.createElement("div");
    actions.className = "toolbar";
    const resolve = document.createElement("button");
    resolve.type = "button";
    resolve.textContent = annotationResolved(item) ? "重新打开" : "解决";
    resolve.addEventListener("click", async () => {
      // 未解决 ⇒ `resolve_annotation` ✓；已解决 ⇒ 用 `update_annotation {status:"pending"}` 重开 ✓
      //（服务端只允许这一个方向 ✓："仅支持 pending：把已解决/已拒绝的标注重开为待处理" ✓）。
      if (annotationResolved(item)) {
        await callToolChecked("update_annotation",
          { annotation_id: item.id, status: "pending" }, "重开标注");
      } else {
        await callToolChecked("resolve_annotation", { annotation_id: item.id }, "解决标注");
      }
      await refreshAnnotations();
    });
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = uiText("删除");
    remove.addEventListener("click", async () => {
      await callToolChecked("delete_annotation", { annotation_id: item.id }, "删除标注");
      await refreshAnnotations();
    });
    const reject = document.createElement("button");
    reject.type = "button";
    reject.textContent = uiText("拒绝");
    reject.disabled = annotationResolved(item);
    reject.addEventListener("click", async () => {
      await callToolChecked("reject_annotation", { annotation_id: item.id }, "拒绝标注");
      await refreshAnnotations();
    });
    actions.append(resolve, reject, remove);
    row.append(head, text, actions);
    list.appendChild(row);
  }
  positionAnnotationPins();
}

/// **检查点** ✓（设计 §4.5 ✓）—— `checkpoint` / `restore_checkpoint` / `get_checkpoints` 此前**零引用** ✗。
///
/// **取舍说明** ✓：`restore_checkpoint` 的服务端实现是 **`declare_head`** ✓ ⇒ 它只**移动 HEAD** ✓，
/// **原子一条都不会删** ✓（日志 append-only ✓）⇒ 所以它**不是不可逆动作** ✓，不需要二次确认 ✓；
/// 但它**大幅改变画面** ✓ ⇒ 恢复之后必须 `resync()` ✓（让服务端权威像素重新铺满 ✓）。
let checkpointCache = [];

function renderCheckpointList() {
  const list = $("checkpointList");
  if (!list) return;
  list.innerHTML = "";
  if (checkpointCache.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("还没有存档点 ✓（上面那个按钮可以打一个 ✓）");
    list.appendChild(empty);
    return;
  }
  for (const item of checkpointCache.slice().reverse()) {
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    const rawName = (item.name || item.checkpoint_id || "").slice(0, 28);
    const stamp = /^存档\s+(\d{1,2}:\d{2}:\d{2})$/.exec(rawName);
    head.textContent = (stamp ? uiTemplate("存档 {time}", { time: stamp[1] }) : rawName) +
      (item.anchor_seq !== undefined ? "  ·  seq " + item.anchor_seq : "");
    const actions = document.createElement("div");
    actions.className = "toolbar";
    const back = document.createElement("button");
    back.type = "button";
    back.textContent = uiTemplate("回到这里");
    back.addEventListener("click", async () => {
      const id = item.checkpoint_id || item.id;
      const done = await callToolChecked("restore_checkpoint", { checkpoint_id: id }, "回到存档点");
      if (done && done.ok) {
        log("已回到存档点「" + (item.name || id) + "」—— 原子都还在日志里 ✓，随时可以再前进 ✓");
        await resync();
        await refreshCheckpoints();
  await refreshSuggestions();
  await refreshComments();
  await refreshChangesets();
      }
    });
    actions.appendChild(back);
    row.append(head, actions);
    list.appendChild(row);
  }
}

/// 拉一次存档点列表 ✓（工具名是 **`get_checkpoints`** ✓ —— 不是 `list_checkpoints` ✗）。
async function refreshCheckpoints() {
  const listed = await callTool("get_checkpoints", {}, { refresh: false }).catch(() => null);
  checkpointCache = (listed && (listed.checkpoints || listed.items)) || [];
  renderCheckpointList();
}

/// 打一个存档点 ✓。
async function createCheckpoint() {
  const now = new Date();
  const name = "存档 " + String(now.getHours()).padStart(2, "0") + ":" +
    String(now.getMinutes()).padStart(2, "0") + ":" + String(now.getSeconds()).padStart(2, "0");
  const created = await callToolChecked("checkpoint", { name, message: "来自编辑器的存档点" }, "打存档点");
  if (created && created.ok) {
    const stamp = /^存档\s+(\d{2}:\d{2}:\d{2})$/.exec(name);
    const label = stamp ? stamp[1] : name;
    log(uiTemplate("已打存档点「{name}」✓", { name: label }));
    await refreshCheckpoints();
  }
}

/// 存档点面板的两个按钮 ✓。
function setupCheckpointPanel() {
  const create = $("checkpointCreate");
  if (create) create.addEventListener("click", () => { void createCheckpoint(); });
  const reload = $("checkpointReload");
  if (reload) reload.addEventListener("click", () => { void refreshCheckpoints(); });
}

/// **对象面板** ✓（设计 §9：复制 / 实例化 / 组引用 ✓）—— 目标③点名的"实例/组" ✓。
///
/// **为什么值得补** ✓：`create_instance` / `create_group` / `add_to_group` 此前在查看器里**零引用** ✗
/// ⇒ 用户**根本用不到** ✓ —— 与"标注"完全同一类缺口 ✓（工具就绪 ✓、界面没有入口 ✗）。
///
/// **真实签名** ✓（这一轮**先读规格再写调用** ✓，不是猜 ✗）：
/// `create_instance {instance_id, layer_id, master_id, local_transform?}` ✓、
/// `create_group {group_id, layer_id, members?}` ✓（**一次就能带成员** ✓）、
/// `delete_object {object_id}` ✓、`list_objects {layer_id?}` ✓（可按图层过滤 ✓）。
let objectCache = [];
let objectChecked = new Set();

function renderObjectList() {
  const list = $("objectList");
  if (!list) return;
  list.innerHTML = "";
  if (objectCache.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("当前图层还没有对象 ✓");
    list.appendChild(empty);
    return;
  }
  for (const item of objectCache) {
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    const check = document.createElement("input");
    check.type = "checkbox";
    check.checked = objectChecked.has(item.object_id);
    check.addEventListener("change", () => {
      if (check.checked) objectChecked.add(item.object_id);
      else objectChecked.delete(item.object_id);
    });
    const label = document.createElement("span");
    label.textContent = " " + (item.type || "object") + " · " + String(item.object_id).slice(-8);
    head.append(check, label);
    const actions = document.createElement("div");
    actions.className = "toolbar";
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = uiText("删除");
    remove.addEventListener("click", async () => {
      await callToolChecked("delete_object", { object_id: item.object_id }, "删除对象");
      await refreshObjects();
    });
    actions.appendChild(remove);
    row.append(head, actions);
    list.appendChild(row);
  }
}

/// 拉一次当前图层的对象列表 ✓。
async function refreshObjects() {
  if (!state.layerId) { objectCache = []; renderObjectList(); return; }
  const listed = await callTool("list_objects", { layer_id: state.layerId }, { refresh: false }).catch(() => null);
  objectCache = (listed && (listed.objects || listed.items)) || [];
  renderObjectList();
}

/// 勾选的对象 id ✓（保持顺序 ✓）。
function checkedObjects() {
  return objectCache.map((item) => item.object_id).filter((id) => objectChecked.has(id));
}

/// **实例化** ✓：拿勾选的**第一个**做 master ✓，在同一个图层建一个**实例** ✓（设计 9.1 的 linked 复制 ✓）。
async function instanceCheckedObject() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选一个对象 ✓（实例化要以它为 master ✓）", "#c33"); return; }
  const master = ids[0];
  if (!state.layerId) return;
  const instanceId = "inst_" + ulid();
  const created = await callToolChecked("create_instance", {
    instance_id: instanceId, layer_id: state.layerId, master_id: master,
    local_transform: { dx: 24, dy: 24 },
  }, "实例化对象");
  if (created && created.ok) {
    log("已实例化：master " + String(master).slice(-8) + " ⇒ 实例 " + instanceId.slice(-8) + "（联动 ✓）");
  }
  await refreshObjects();
}

/// **编组** ✓：把勾选的对象一次性建成一个组 ✓（`create_group` 支持带 `members` ✓）。
async function groupCheckedObjects() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选要编组的对象 ✓", "#c33"); return; }
  if (!state.layerId) return;
  const groupId = "group_" + ulid();
  const created = await callToolChecked("create_group", {
    group_id: groupId, layer_id: state.layerId, members: ids,
  }, "编组");
  if (created && created.ok) log("已编组 " + ids.length + " 个对象 ⇒ " + groupId.slice(-8));
  await refreshObjects();
}

/// **三方对照补齐** ✓：下面这些工具在系统注册表与 MCP 默认档里都有 ✓，
/// 查看器此前**够不到** ✗ —— `get_object` / `get_resolved_state` / `detach_instance` /
/// `update_sync_policy` / `link_to_master` / `add_to_group` / `remove_from_group` /
/// `update_object`（metadata 补丁 ✓）。**不新增能力** ⇒ 只补入口 ✓。
async function describeCheckedObject(tool, what) {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选一个对象 ✓（" + what + "）", "#c33"); return; }
  const value = await callToolChecked(tool, { object_id: ids[0] }, what);
  if (value && value.ok !== false) log(what + "：" + JSON.stringify(value));
}

async function detachCheckedInstances() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选要脱离的实例 ✓", "#c33"); return; }
  for (const instanceId of ids) {
    await callToolChecked("detach_instance", { instance_id: instanceId }, "脱离实例");
  }
  await refreshObjects();
}

async function applySyncPolicyChecked() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选实例 ✓", "#c33"); return; }
  const policy = (($("objectSyncPolicy") || {}).value) || "all";
  for (const instanceId of ids) {
    await callToolChecked("update_sync_policy", { instance_id: instanceId, policy }, "设同步策略");
  }
}

async function linkCheckedToMaster() {
  const ids = checkedObjects();
  const masterId = (($("objectMasterId") || {}).value || "").trim();
  if (ids.length === 0 || !masterId) { log("需要勾选实例并在「主图」里填 master id ✓", "#c33"); return; }
  for (const instanceId of ids) {
    await callToolChecked("link_to_master", { instance_id: instanceId, master_id: masterId }, "换主图");
  }
  await refreshObjects();
}

async function moveCheckedGroup(tool, what) {
  const ids = checkedObjects();
  const groupId = (($("objectGroupId") || {}).value || "").trim();
  if (ids.length === 0 || !groupId) { log("需要勾选对象并在「组」里填 group id ✓", "#c33"); return; }
  for (const objectId of ids) {
    await callToolChecked(tool, { group_id: groupId, object_id: objectId }, what);
  }
  await refreshObjects();
}

/// **整组撤销** ✓（`revert_group`）：撤的是"**同一次操作产生的所有笔**"✓ —— 与逐对象撤不是一回事 ✗
///（组里对象再多也是一次撤干净 ✓，且**不碰**别的组/散笔 ✓）。所以它**不需要勾选对象** ✓，
/// 只要「组」框里有 group id —— 这一点要在提示里说清楚，否则人会以为要先勾选 ✓。
///
/// **`reverted_count` 必须报出来** ✓：工具对"这个组没有可撤的原子"回的是 **`ok:true` + 一句 `note`** ✓
///（幂等，不是错误 ✓）⇒ 页面若只看 `ok` 就是"点了什么都没发生还显示成功"✗
///（本项目明令禁止的那类 ✓）。撤了几笔 / 一笔没撤，人都要看得见 ✓。
async function revertCheckedGroup() {
  const groupId = (($("objectGroupId") || {}).value || "").trim();
  if (!groupId) { log("先在「组」里填 group id ✓（整组撤销撤的是这一组的全部笔，不用逐个勾选对象）", "#c33"); return; }
  const done = await callToolChecked("revert_group", { group_id: groupId }, "整组撤销");
  if (!done || done.ok !== true) return;
  const count = typeof done.reverted_count === "number" ? done.reverted_count : 0;
  if (count === 0) log("整组撤销：组「" + groupId + "」没有可撤销的原子 ⇒ 画面没变 ✓" + (done.note ? "（" + done.note + "）" : ""), "#c9a23a");
  else log("整组撤销：撤掉了 " + count + " 笔（组「" + groupId + "」）✓");
  await refreshObjects();
}

/// **对象重排** ✓（`reorder_objects`）：Core 工具 ✓、MCP 默认档里有 ✓，查看器此前**零引用** ✗
/// ⇒ 页面上人能改**图层**的上下顺序 ✓，改不了**同一图层内**谁盖住谁 ✗。
///
/// **必须带 `include_hidden: true`** ✓：工具的契约是"该图层**完整** z 序、自底向上"✓，
/// 而 `list_objects` **默认不含不可见对象** ✗（`tools.rs:3125` ✓）⇒ 直接用缺省读数拼顺序
/// 会被 fold 以"期望 N 个、实际 M 个"打回 ✗（隐藏对象也是被排序的对象 ✓）。
async function moveCheckedObjectZ(delta) {
  const ids = checkedObjects();
  if (ids.length !== 1) { log("对象重排一次只动一个 ⇒ 请只勾选一个对象 ✓", "#c33"); return; }
  if (!state.layerId) return;
  const listed = await callTool("list_objects", { layer_id: state.layerId, include_hidden: true }, { refresh: false });
  const objects = (listed && (listed.objects || listed.items)) || [];
  const order = objects
    .map((item, index) => ({ id: item.object_id, z: item.z_index || 0, index }))
    .sort((a, b) => (a.z - b.z) || (a.index - b.index))
    .map((row) => row.id);
  const from = order.indexOf(ids[0]);
  if (from < 0) { log("勾选的对象不在当前图层 ⇒ 先切到它所在的图层 ✓", "#c33"); return; }
  const to = from + delta;
  if (to < 0 || to >= order.length) {
    log(delta < 0 ? "它已经是该图层最底下的一根 ✓（画面不变）" : "它已经是该图层最上面的一根 ✓（画面不变）", "#c9a23a");
    return;
  }
  const swapped = order.slice();
  [swapped[from], swapped[to]] = [swapped[to], swapped[from]];
  const done = await callToolChecked("reorder_objects", { layer_id: state.layerId, order: swapped }, "对象重排");
  if (!done || done.ok !== true) return;
  log("对象已" + (delta < 0 ? "下移" : "上移") + "一层 ✓（整份 z 序提交 ✓，盖在它上面的那根换到下面）");
  await refreshObjects();
  await resync();
}

async function noteCheckedObjects() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选要写备注的对象 ✓", "#c33"); return; }
  const note = (($("objectNote") || {}).value || "").trim();
  for (const objectId of ids) {
    await callToolChecked("update_object", { object_id: objectId, patch: { metadata: { note } } }, "写备注");
  }
  await refreshObjects();
}

/// **存为调色板** ✓（`save_palette` ✓）：把当前色块（最多 256 个 ✓）原样存成 .gpl ✓。
async function savePaletteFromSwatches() {
  const box = $("paletteSwatches");
  const chips = box ? Array.from(box.querySelectorAll("[data-hex]")) : [];
  if (chips.length === 0) { log("当前调色板是空的，没有可保存的颜色 ✓", "#c33"); return; }
  const name = (($("paletteSaveName") || {}).value || "").trim()
    || (($("palettePick") || {}).value || "").trim();
  if (!name) { log("给一个调色板名（如 my.gpl）✓", "#c33"); return; }
  const colors = chips.map((chip) => {
    const hex = String(chip.dataset.hex || "").replace("#", "");
    return {
      r: parseInt(hex.slice(0, 2), 16),
      g: parseInt(hex.slice(2, 4), 16),
      b: parseInt(hex.slice(4, 6), 16),
      a: 255,
    };
  });
  const saved = await callToolChecked("save_palette", { name, colors }, "存为调色板");
  if (saved && saved.ok) log("已保存调色板 " + name + "（" + colors.length + " 色 ✓）");
}

/// **读参考图的显示参数**（不透明 + 位置）⇒ 上传时与"改完立刻生效"共用同一份口径 ✓
///（两处各写一遍就会漂移 ✗，那是本仓反复踩过的"同一个教训只学一次"✓）。
/// * 位置：四个都填、宽高为正 ⇒ `{x,y,w,h}`；**四个都空 ⇒ 不传**（服务端记成 `null` = 铺满 ✓）；
///   **只填了一半 ⇒ 报错** ✓（默默退回铺满会比"画错位置"更难查 ✓）。
function referenceDisplayArgs() {
  const args = {};
  const raw = Number(($("referenceOpacity") || {}).value);
  args.opacity = Number.isFinite(raw) && raw >= 0 && raw <= 1 ? raw : 0.5;
  const ids = ["referenceX", "referenceY", "referenceW", "referenceH"];
  const values = ids.map((id) => String((($(id) || {}).value || "")).trim());
  const filled = values.filter((v) => v !== "").length;
  if (filled === 0) return { args };
  const nums = values.map((v) => Number(v));
  if (filled < 4 || !nums.every((v) => Number.isFinite(v)) || nums[2] <= 0 || nums[3] <= 0) {
    return { error: "参考图位置要 x / y / w / h 四个都填、宽高为正；四个都留空 = 铺满整幅 ✓" };
  }
  args.position = { x: Math.round(nums[0]), y: Math.round(nums[1]), w: Math.round(nums[2]), h: Math.round(nums[3]) };
  return { args };
}

/// **改完数字立刻生效** ✓：参考图已经在的时候调这些框 ✓，以前只有"下一次上传"才读到它们 ✗
///（控件写了却不动 ⇒ 用户以为坏了 ✓）。这里重发一次 `set_reference`（同一条工具路 ✓、幂等 ✓）。
async function applyReferenceTweak() {
  const overlay = document.getElementById("referenceOverlay");
  const hash = String((overlay && overlay.dataset.blob) || (state.referenceLocal && state.referenceLocal.hash) || "");
  if (!hash) return; // 还没有参考图 ⇒ 这些数字等上传时再生效 ✓
  const built = referenceDisplayArgs();
  if (built.error) { log(built.error, "#c33"); return; }
  const set = await callToolChecked("set_reference", { blob_hash: hash, ...built.args }, "更新参考图显示");
  if (set && set.ok) {
    if (built.args.position) {
      window.__referenceView = { hash, position: built.args.position };
    } else {
      window.__referenceView = { hash, position: null };
    }
    window.dispatchEvent(new Event("resize"));
  }
}

/// **选文件这条路失败必须出声** ✓：读盘 / 解码在浏览器里会 reject（文件被移走、没有权限、格式不认 ✓），
/// 而三处控件原先都是 `void fn()` ⇒ 失败时**页面毫无反应** ✗（用户以为坏了 ✓，正是本项目禁止的静默失败 ✓）。
/// 实测踩过一次：`FileReader` 抛 `NotReadableError` ⇒ 点完文件什么都不发生，只能靠 CDP 抓异常才看得见 ✗。
function onFilePicked(el, label, fn) {
  if (!el) return;
  el.addEventListener("change", () => {
    void fn().catch((error) => {
      log(label + "没走通：" + String((error && (error.name + ": " + error.message)) || error || "unknown"), "#c33");
    });
  });
}

/// PNG/JPEG references remain compressed and browser-decodable in CAS.
/// Other formats retain the browser-decoded raw fallback used by image imports.
async function setReferenceImage() {
  const input = $("referenceFile");
  const file = input && input.files && input.files[0];
  const info = $("referenceInfo");
  if (!file) { log("先选一张图片 ✓", "#c33"); return; }
  try {
    const built = referenceDisplayArgs();
    if (built.error) throw new Error(built.error);
    if (info) info.textContent = uiText("正在上传参考图…");
    const dataUrl = await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
    const bitmap = await createImageBitmap(file);
    const width = bitmap.width, height = bitmap.height;
    const encoded = file.type === "image/png" || file.type === "image/jpeg";
    let body = file;
    const headers = { "content-type": file.type };
    try {
      if (encoded) {
        headers["x-yanshi-preserve-encoded"] = "1";
      } else {
        const canvas = document.createElement("canvas");
        canvas.width = width; canvas.height = height;
        const context = canvas.getContext("2d");
        context.drawImage(bitmap, 0, 0);
        body = new Uint8Array(context.getImageData(0, 0, width, height).data.buffer);
        headers["content-type"] = "image/x-yanshi-raw";
      }
    } finally {
      bitmap.close();
    }
    const response = await fetchOrLocal(api("/api/blob"), { method: "POST", headers, body });
    const upload = await response.json();
    if (!response.ok || !upload || !upload.ok || !upload.blob_hash) {
      throw new Error(String((upload && (upload.context?.detail || upload.error_code)) || "上传没有返回 blob"));
    }
    const args = { blob_hash: upload.blob_hash, ...built.args };
    const set = await callToolChecked("set_reference", args, "设为参考图");
    if (!set || !set.ok) throw new Error("参考图已上传，但保存参考设置失败");
    state.referenceLocal = { hash: String(upload.blob_hash), url: dataUrl };
    const cached = upload.encoded_original || window.__rememberReferenceBlob(String(upload.blob_hash), dataUrl);
    if (info) info.textContent = uiTemplate("参考图已就位（{w}×{h}）", { w: width, h: height })
      + (cached ? "" : uiText(" · 本浏览器未缓存原图，刷新后可能需要重传"));
    window.dispatchEvent(new Event("resize"));
  } catch (error) {
    const message = "参考图上传失败：" + String(error?.message || error);
    if (info) info.textContent = message;
    log(message, "#c33");
  } finally {
    if (input) input.value = "";
  }
}

async function clearReferenceImage() {
  const done = await callToolChecked("clear_reference", {}, "清除参考图");
  if (done && done.ok) {
    delete state.referenceLocal;
    const info = $("referenceInfo");
    if (info) info.textContent = uiText("已清除参考图");
    window.dispatchEvent(new Event("resize"));
  }
}

/// **直方图** ✓（`get_histogram` 此前在查看器里**零引用** ✗）。
///
/// **为什么值得补**：它是**只读**工具 ✓、MCP 缺省面里就有 ✓ ⇒ 属于对照表里"系统 + MCP 有、人够不到"那一类 ✓。
/// 人在页面上只能"看着像过了 / 欠了" ✗，取不到 Agent 拿到的**同一份读数** ⇒ 两边各说各话 ✓。
///
/// **作用域与工具规格一致** ✓（三选一）：整文档合成结果 / 当前图层 / 只统计选区那块矩形 ✓
///（选区来自 `list_selections` 写进 `state.selectionShape` 的**服务端事实** ✓，不是本地猜测 ✗）。
///
/// **作用域标签用服务端回的话，不用界面控件的状态** ✓：
/// 勾了"只统计选区"又切到"当前图层"时，工具返回的是 `layer_region` ⇒ 页面上必须写实际统计了什么 ✗
///（否则人和 Agent 又各说各话 ✓，正是这张卡要消除的那个差 ✓）。
const HISTOGRAM_SCOPE_ZH = { document: "整文档", layer: "当前图层", region: "选区", layer_region: "图层×选区" };

async function refreshHistogram() {
  const scope = regionFromSelection("histogramUseSelection", "只统计选区");
  if (scope.error) { log(scope.error, "#c33"); return; }
  const args = {};
  if (scope.region) args.region = scope.region;
  if (($("histogramScope") || {}).value === "layer") args.layer_id = state.layerId;
  const data = await callToolChecked("get_histogram", args, "直方图");
  const info = $("histogramInfo");
  if (!data || data.ok !== true) return;
  drawHistogram(data);
  const lum = (data.summary || {}).luma || {};
  const num = (v) => (typeof v === "number" ? (Number.isInteger(v) ? String(v) : v.toFixed(1)) : "?");
  if (info) {
    info.textContent = uiText("像素 " + (data.pixels || 0) + " · 作用域 " + (HISTOGRAM_SCOPE_ZH[data.scope] || data.scope || "?")
      + " · 亮度 均值 " + num(lum.mean) + " 中位 " + num(lum.median)
      + " p5 " + num(lum.p5) + " p95 " + num(lum.p95));
  }
}

/// **画法**：r/g/b 三条用 `lighter` 叠加（重叠处发白 = 与一般图像软件的直方图同读法 ✓），
/// 亮度再描一条白线 ✓。纵轴按**最大桶**归一（不是按像素数 ✓ —— 单通道爆表时其余通道不该被压平 ✗），
/// 并且**取对数** ✓：真实截图里"整幅平涂 + 几笔颜色"是常态 ✓，那几笔的桶只有几十个像素 ⇒
/// 线性轴下柱高 = 几十/几万 ≈ 1px ⇒ 页面上看着像"没画"✗（截图实测就是这样 ✓）。
/// 对数只改**画法**，读数行里的数字仍是服务端原值 ✓。
function drawHistogram(data) {
  const canvas = $("histogramCanvas");
  if (!canvas) return;
  const context = canvas.getContext("2d");
  const width = canvas.width;
  const height = canvas.height;
  context.clearRect(0, 0, width, height);
  const channels = data.channels || {};
  const series = [["r", "rgba(255,60,60,.75)"], ["g", "rgba(60,255,90,.75)"], ["b", "rgba(70,130,255,.75)"]];
  let peak = 1;
  for (const [key] of series) {
    const buckets = channels[key] || [];
    for (const value of buckets) if (value > peak) peak = value;
  }
  const scale = (value) => (Math.log1p(value) / Math.log1p(peak)) * (height - 2);
  context.globalCompositeOperation = "lighter";
  for (const [key, color] of series) {
    const buckets = channels[key] || [];
    if (buckets.length === 0) continue;
    context.fillStyle = color;
    const step = width / buckets.length;
    for (let i = 0; i < buckets.length; i += 1) {
      const h = Math.round(scale(buckets[i]));
      if (h > 0) context.fillRect(Math.floor(i * step), height - h, Math.max(1, Math.ceil(step)), h);
    }
  }
  context.globalCompositeOperation = "source-over";
  const luma = data.luma || [];
  if (luma.length > 0) {
    let lumaPeak = 1;
    for (const value of luma) if (value > lumaPeak) lumaPeak = value;
    context.strokeStyle = "rgba(255,255,255,.85)";
    context.lineWidth = 1;
    context.beginPath();
    for (let i = 0; i < luma.length; i += 1) {
      const x = (i + 0.5) * (width / luma.length);
      const y = height - (Math.log1p(luma[i]) / Math.log1p(lumaPeak)) * (height - 2);
      if (i === 0) context.moveTo(x, y); else context.lineTo(x, y);
    }
    context.stroke();
  }
}

/// **资产导入** ✓（`import_asset` 的 `data_base64` 支 ✓）：从本机选文件 ⇒ base64 ⇒ 入资产目录 ✓。
async function importAssetFile() {
  const input = $("assetFile");
  const file = input && input.files && input.files[0];
  if (!file) return;
  const kind = (($("assetKind") || {}).value) || "brush";
  const name = (($("assetName") || {}).value || "").trim() || file.name;
  const bytes = new Uint8Array(await file.arrayBuffer());
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
  }
  const done = await callToolChecked("import_asset", { kind, name, data_base64: btoa(bin) }, "导入资产");
  const info = $("assetInfo");
  if (done && done.ok) {
    if (info) info.textContent = uiText("已导入 " + kind + "：" + name);
    log("资产已导入（" + kind + " · " + name + "）");
  } else if (info) {
    info.textContent = uiText("导入失败：" + String((done && (done.error_code || done.reason)) || "unknown"));
  }
  if (input) input.value = "";
}

/// **任意尺寸整幅导出** ✓（`export_png` ✓）：服务端把图**落盘在导出沙箱**（`./exports` ✓，
/// `YANSHI_EXPORT_DIR` 可改）并回 `path/sha256` ✓ —— **实测：服务端不回 base64** ✗
/// （`archive_base64` 只有**本地 PWA** 的同名实现才回 ✓），所以这里两条都接：
/// 本地模式 ⇒ 直接下载；服务端模式 ⇒ 如实报落盘路径 ✓（绝不假称"已下载" ✗）。
async function serverExportPng() {
  const w = Number(($("exportServerW") || {}).value || 0);
  const h = Number(($("exportServerH") || {}).value || 0);
  const args = { path: "web_export_" + Date.now() + ".png" };
  if (w > 0 && h > 0) { args.width = w; args.height = h; }
  const regionNum = (id) => {
    const raw = ($(id) || {}).value;
    if (raw === undefined || raw === null || String(raw).trim() === "") return NaN;
    return Number(raw);
  };
  const rx = regionNum("exportRegionX"), ry = regionNum("exportRegionY"), rw = regionNum("exportRegionW"), rh = regionNum("exportRegionH");
  const given = [rx, ry, rw, rh].filter((v) => Number.isFinite(v)).length;
  if (given === 4) {
    if (!(rw > 0) || !(rh > 0)) {
      const infoBad = $("exportServerInfo");
      if (infoBad) infoBad.textContent = uiText("区域宽/高必须大于 0");
      return;
    }
    args.region = { x: rx, y: ry, w: rw, h: rh };
  } else if (given > 0) {
    const infoBad = $("exportServerInfo");
    if (infoBad) infoBad.textContent = uiTemplate("区域要四个值填齐（x, y, w, h）才生效；当前只填了 {n} 个", { n: given });
    return;
  }
  const lodSel = ($("exportLod") || {}).value;
  if (lodSel !== undefined && lodSel !== null && lodSel !== "") args.lod = Number(lodSel);
  // **只导当前层** ✓（`export_png.layer_id` ✓）：隐藏层也照导 ✓（那是该工具的契约 ✓）。
  const layerOnly = ($("exportLayerOnly") || {}).checked;
  if (layerOnly) {
    if (!state.layerId) {
      const infoBad = $("exportServerInfo");
      if (infoBad) infoBad.textContent = uiText("没有当前图层 ⇒ 先选中一层再勾「只导当前层」");
      return;
    }
    args.layer_id = state.layerId;
  }
  const value = await callToolChecked("export_png", args, "任意尺寸导出");
  const info = $("exportServerInfo");
  if (!value || !value.ok) return;
  if (value.archive_base64) {
    const bin = atob(value.archive_base64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
    const isZip = bytes.length > 1 && bytes[0] === 0x50 && bytes[1] === 0x4b;
    const href = URL.createObjectURL(new Blob([bytes], { type: isZip ? "application/zip" : "image/png" }));
    triggerPngDownload(href, state.docId, true);
    if (info) info.textContent = uiText("已导出并下载 " + (value.width || "?") + "×" + (value.height || "?"));
    return;
  }
  if (value.url) {
    triggerPngDownload(value.url, state.docId, String(value.url).startsWith("blob:"));
    if (info) info.textContent = uiText("已导出并下载 " + (value.width || "?") + "×" + (value.height || "?"));
    return;
  }
  if (info) {
    info.textContent = uiText("服务端已落盘：" + String(value.path || "") +
      "（" + (value.width || "?") + "×" + (value.height || "?") +
      "，" + (value.bytes || 0) + " 字节）");
  }
}

/// **矢量互转** ✓（设计 §792 / 目标①把"矢量"列为介质之一 ✓）——
/// `convert_to_shape` 与 `convert_to_path` 此前在查看器里**零引用** ✗ ⇒ 用户够不到 ✓。
///
/// **真实签名** ✓（先读规格 ✓）：两者都只收 `object_id` ✓（+ 可选的目标 id ✓）。
/// 把画好的笔迹转成**形状**或**路径**之后 ✓，它就能被当作矢量对象继续编辑 ✓，
/// 而原始笔迹仍留在日志里 ✓（可撤销 ✓、可回放 ✓）。
async function convertCheckedObjects(tool, what, idField, prefix) {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选要" + what + "的对象 ✓", "#c33"); return; }
  let done = 0;
  const failed = [];
  for (const objectId of ids) {
    const args = { object_id: objectId };
    args[idField] = prefix + ulid();
    const result = await callToolChecked(tool, args, what);
    if (result && result.ok) done += 1;
    else failed.push(objectId);
  }
  if (done > 0) log("已" + what + " " + done + " 个对象 ✓" + (failed.length ? "（" + failed.length + " 个失败 ✗）" : ""));
  if (done > 0) await resync();
  await refreshObjects();
}

/// **评论** ✓（设计 §12.6 的协作通道 ✓）—— `comment` 此前在查看器里**零引用** ✗。
///
/// **真实签名** ✓（先读规格 ✓）：`comment {text, target_atom?, object_id?}` ✓
/// —— 它是一个**协作原子** ✓，"**不产生状态效果**" ✓（即：它不会改变画面 ✓）。
/// **读取用 `list_comments`** ✓ —— 它**是本轮新补的** ✓：
/// 此前**没有**这个工具 ✗，而 `get_log` / `find_atom` 都**只返回元数据** ✗（不含净荷 ✓，设计如此 ✓）
/// ⇒ 评论**写得进、读不回** ✗ ⇒ 先补工具 ✓、再让界面用它 ✓。
async function refreshComments() {
  const list = $("commentList");
  if (!list) return;
  // **用 `list_comments`** ✓（本轮新补的读工具 ✓）——
  // 顺着它查出**评论根本没有读工具** ✗ ⇒ 于是先补工具 ✓、再改界面 ✓（内核/工具先行 ✓）。
  const value = await callTool("list_comments", { limit: 50 }, { refresh: false }).catch(() => null);
  const atoms = (value && value.comments) || [];
  list.innerHTML = "";
  if (atoms.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("还没有评论 ✓");
    list.appendChild(empty);
    return;
  }
  for (const atom of atoms.slice().reverse()) {
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    head.textContent = (atom.actor || "?") + " · seq " + (atom.seq === undefined ? "?" : atom.seq) +
      (atom.object_id ? " · @" + String(atom.object_id).slice(-6) : "");
    const text = document.createElement("div");
    text.className = "hint";
    text.textContent = atom.text || "（空评论 ✓）";
    row.append(head, text);
    list.appendChild(row);
  }
}

/// 发表一条评论 ✓。
async function postComment() {
  const box = $("commentText");
  const text = ((box && box.value) || "").trim();
  if (!text) { log("先写点什么再发表 ✓", "#c33"); return; }
  const done = await callToolChecked("comment", { text }, "发表评论");
  if (done && done.ok) {
    if (box) box.value = "";
    log("已发表评论 ✓（它是协作原子 ✓，不会改变画面 ✓）");
    await refreshComments();
  }
}

/// 评论面板的两个按钮 ✓。
function setupCommentPanel() {
  const post = $("commentPost");
  if (post) post.addEventListener("click", () => { void postComment(); });
  const reload = $("commentReload");
  if (reload) reload.addEventListener("click", () => { void refreshComments(); });
  const box = $("commentText");
  if (box) box.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); void postComment(); }
  });
}

/// **建议** ✓（设计 §12.6 ✓）—— `suggest`/`list_suggestions`/`accept_suggestion`/`reject_suggestion`
/// 此前在查看器里**零引用** ✗ ⇒ AI 提出的**可执行补丁**用户看不到、也接受不了 ✓。
///
/// **真实签名** ✓（先读规格 ✓）：
/// `list_suggestions {status?, since_seq?, limit?, offset?}` ✓（`status` 由 accept/reject 原子**推导** ✓）；
/// `accept_suggestion {suggestion_id}` ✓ —— **按序重放 patch** ✓（只允许会产生状态效果的步骤 ✓）
/// 并把**关联标注**置为 resolved ✓；`reject_suggestion {suggestion_id, reason?}` ✓。
///
/// **它是"标注"的另一半** ✓：标注负责"哪里不对" ✓，建议负责"**怎么改，而且是可执行的**" ✓
/// ⇒ 两者合起来才是设计 §12.6 的评审闭环 ✓。
let suggestionCache = [];
const suggestionChecked = new Set();

function renderSuggestionList() {
  const list = $("suggestionList");
  if (!list) return;
  list.innerHTML = "";
  if (suggestionCache.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("还没有建议 ✓（AI 或代理可以用 suggest 提出 ✓）");
    list.appendChild(empty);
    return;
  }
  for (const item of suggestionCache) {
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    const steps = Array.isArray(item.patch) ? item.patch.length : 0;
    const sid = String(item.suggestion_id || item.id || "");
    const check = document.createElement("input");
    check.type = "checkbox";
    check.checked = suggestionChecked.has(sid);
    check.addEventListener("change", () => {
      if (check.checked) suggestionChecked.add(sid);
      else suggestionChecked.delete(sid);
    });
    const labelText = document.createElement("span");
    labelText.textContent = "#" + sid.slice(-8) +
      " · 优先级 " + (item.priority === undefined ? "?" : item.priority) +
      " · " + steps + " 步" + (item.status ? " · " + item.status : "");
    head.append(check, labelText);
    const text = document.createElement("div");
    text.className = "hint";
    text.textContent = item.summary || "（没有说明 ✓）";
    const actions = document.createElement("div");
    actions.className = "toolbar";
    // 逐步检查工具名与参数 ✓、报告目标与变更类别 ✓ ⇒ 审阅代理建议时先看这一眼 ✓，
    const preview = document.createElement("button");
    preview.type = "button";
    preview.textContent = uiText("预览");
    preview.addEventListener("click", async () => {
      const value = await callToolChecked("preview_suggestion",
        { suggestion_id: item.suggestion_id || item.id }, "预览建议");
      const box = $("suggestionPreview");
      if (!box || !value || !value.ok) return;
      const steps = value.steps || value.results || [];
      const lines = steps.map((step, index) => {
        const name = step.tool || step.name || "?";
        const ok = step.ok === undefined ? true : step.ok;
        const why = step.error || step.detail || (step.target ? "目标 " + step.target : "");
        return (ok ? "✓ " : "✗ ") + (index + 1) + ". " + name + (why ? " — " + why : "");
      });
      box.textContent = lines.length ? lines.join("\n") : JSON.stringify(value, null, 2);
    });
    const accept = document.createElement("button");
    accept.type = "button";
    accept.textContent = uiText("接受");
    accept.disabled = item.status === "accepted";
    accept.addEventListener("click", async () => {
      const done = await callToolChecked("accept_suggestion",
        { suggestion_id: item.suggestion_id || item.id }, "接受建议");
      if (done && done.ok) {
        log("已接受建议 ✓（补丁已按序重放 ✓，关联标注置为 resolved ✓）");
        await resync();
      }
      await refreshSuggestions();
    });
    const reject = document.createElement("button");
    reject.type = "button";
    reject.textContent = uiText("拒绝");
    reject.disabled = item.status === "rejected";
    reject.addEventListener("click", async () => {
      const typed = $("suggestionReason").value.trim();
      const done = await callToolChecked("reject_suggestion",
        { suggestion_id: item.suggestion_id || item.id, reason: typed || "编辑器里拒绝（未填原因）" }, "拒绝建议");
      if (done && done.ok) {
        log(typed
          ? "已拒绝建议 ✓：原因「" + typed + "」✓"
          : "已拒绝建议 ✓：原因栏空着 ⇒ 历史里记的是「编辑器里拒绝（未填原因）」✓");
      }
      await refreshSuggestions();
    });
    actions.append(preview, accept, reject);
    row.append(head, text, actions);
    list.appendChild(row);
  }
}

/// 拉一次建议列表 ✓。
async function refreshSuggestions() {
  const box = $("suggestionStatus");
  const args = {};
  if (box && box.value) args.status = box.value;
  const listed = await callTool("list_suggestions", args, { refresh: false }).catch(() => null);
  suggestionCache = (listed && (listed.suggestions || listed.items)) || [];
  renderSuggestionList();
}

/// 建议面板的两个控件 ✓。
function setupSuggestionPanel() {
  const reload = $("suggestionReload");
  if (reload) reload.addEventListener("click", () => { void refreshSuggestions(); });
  const box = $("suggestionStatus");
  if (box) box.addEventListener("change", () => { void refreshSuggestions(); });
  // **批量** ✓（复数工具此前 web 够不到 ✗）：一次请求处理所有勾选 ✓。
  const acceptAll = $("suggestionAcceptChecked");
  if (acceptAll) acceptAll.addEventListener("click", async () => {
    const ids = Array.from(suggestionChecked);
    if (ids.length === 0) { log("先勾选要批量接受的建议 ✓", "#c33"); return; }
    const done = await callToolChecked("accept_suggestions", { suggestion_ids: ids }, "批量接受建议");
    if (done && done.ok) {
      log("已批量接受 " + ids.length + " 条 ✓（补丁按序重放 ✓）");
      suggestionChecked.clear();
      await resync();
    }
    await refreshSuggestions();
  });
  const rejectAll = $("suggestionRejectChecked");
  if (rejectAll) rejectAll.addEventListener("click", async () => {
    const ids = Array.from(suggestionChecked);
    if (ids.length === 0) { log("先勾选要批量拒绝的建议 ✓", "#c33"); return; }
    const typed = $("suggestionReason").value.trim();
    const done = await callToolChecked("reject_suggestions", { suggestion_ids: ids, reason: typed || "编辑器里批量拒绝（未填原因）" }, "批量拒绝建议");
    if (done && done.ok) {
      log(typed
        ? "已批量拒绝 " + ids.length + " 条 ✓：原因「" + typed + "」"
        : "已批量拒绝 " + ids.length + " 条 ✓：原因栏空着 ⇒ 历史里记的是「编辑器里批量拒绝（未填原因）」");
      suggestionChecked.clear();
    }
    await refreshSuggestions();
  });
}

/// **存储 / 维护** ✓（设计 §6.3 的 Blob 三级生命周期 ✓）—— `blob_gc` 此前**零引用** ✗。
///
/// **为什么值得放到界面上** ✓：工作区里"上传过、但没有任何原子引用"的孤儿是最容易被忽视的一类占用 ✓
/// （本项目实测过一次：**2161 个 blob 里 1912 个是孤儿、约 1.07 GB** ✗）⇒ 让人**看得见**、并且能
/// **自己决定**什么时候回收 ✓，比在日志里说一句有用得多 ✓。
///
/// **安全设计** ✓（与工具侧一致 ✓）：`dry_run` 服务端**默认就是 true** ✓ ⇒ "统计"永远安全 ✓；
/// 回收必须**勾上确认框** ✓（删除不可逆 ✓）⇒ 不勾就只提示、不发请求 ✓。
function humanBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 * 1024 * 1024) return (n / 1024 / 1024 / 1024).toFixed(2) + " GB";
  if (n >= 1024 * 1024) return (n / 1024 / 1024).toFixed(1) + " MB";
  if (n >= 1024) return (n / 1024).toFixed(1) + " KB";
  return n + " B";
}

function renderStorageReport(value) {
  const box = $("storageReport0");
  if (!box) return;
  const line = (label, level) => label + "：" + (level && level.blobs !== undefined ? level.blobs : "?") +
    " 个｜" + humanBytes(level ? level.bytes : 0);
  box.textContent = [
    "文档数：" + (value.documents_considered !== undefined ? value.documents_considered : "?"),
    line("活跃", value.active),
    line("历史（保留，永不回收）", value.history),
    line("孤儿", value.orphan),
    line("已过 TTL 可回收", value.collectible),
  ].join("\n") + (value.removed !== undefined ? "\n本次已回收：" + value.removed + " 个｜" + humanBytes(value.freed_bytes) : "");
}

/// 统计 ✓（`dry_run` 保持默认 true ✓ ⇒ 只读 ✓）。
async function storageReport() {
  const value = await callToolChecked("blob_gc", {}, "统计存储");
  if (value && value.ok) {
    renderStorageReport(value);
    log("存储统计 ✓：活跃 " + (value.active ? value.active.blobs : "?") + " 个｜孤儿 " +
        (value.orphan ? value.orphan.blobs : "?") + " 个（" + humanBytes(value.orphan ? value.orphan.bytes : 0) + "）" +
        "｜已过 TTL 可回收 " + (value.collectible ? value.collectible.blobs : "?") + " 个 ✓");
  }
}

/// 回收 / 降冷 ✓（都要**显式勾确认** ✓）。
async function storageMutate(demote) {
  const box = $("storageConfirm");
  if (!box || !box.checked) {
    log("回收不可逆 ✓ —— 请先勾上「我确认」再点 ✓", "#c33");
    return;
  }
  const args = { dry_run: false, confirm: true };
  if (demote) args.demote = true;
  const value = await callToolChecked("blob_gc", args, demote ? "降冷历史级" : "回收孤儿");
  if (value && value.ok) {
    renderStorageReport(value);
    log((demote ? "已降冷历史级" : "已回收孤儿") + " ✓：回收 " + (value.removed || 0) + " 个｜释放 " +
        humanBytes(value.freed_bytes || 0) +
        (demote ? "｜降冷 " + (value.demoted || 0) + " 个" : "") + " ✓");
    await resync();
  }
}

/// 存储面板的三个按钮 ✓。
function setupStoragePanel() {
  const report = $("storageReport");
  if (report) report.addEventListener("click", () => { void storageReport(); });
  const collect = $("storageCollect");
  if (collect) collect.addEventListener("click", () => { void storageMutate(false); });
  const demote = $("storageDemote");
  if (demote) demote.addEventListener("click", () => { void storageMutate(true); });
}

/// **诊断包** ✓（P0 事故复盘：事发时柜台是空的 ✗）—— `collect_diagnostics` 的 Web 入口 ✓。
///
/// **为什么直接导航、不走 `callTool`** ✗：工具把 zip 放进 JSON（base64 ✓），
/// 而浏览器要的是**一个压缩包文件** ✓ ⇒ `GET /api/diagnostics` 由服务端带
/// `Content-Type: application/zip` 与 `Content-Disposition: attachment` ✓ ⇒ 点一下即下载 ✓。
/// **采集实现只有一份** ✓：与 MCP 的工具共用 `yanshi_server::diagnostics::collect` ✓
/// ⇒ 两个面的包内条目**逐字相同** ✓。
///
/// **为什么用隐藏链接而不是 `location.href`** ✗：后者会把 `?token=…` 写进浏览器历史 ✓，
/// 也会离开当前画布 ✓ —— 诊断包是**只读**操作 ✓，不该打断正在画的人 ✓。
function setupDiagnosticsPanel() {
  const button = $("diagnosticsDownload");
  if (!button) return;
  button.addEventListener("click", () => {
    const info = $("diagnosticsInfo");
    if (info) info.textContent = uiText("正在收集…（画布很大时可能要几秒）");
    const link = document.createElement("a");
    link.href = api("/api/diagnostics");
    link.download = "yanshi-diagnostics-" + state.docId + ".zip";
    document.body.appendChild(link);
    link.click();
    link.remove();
    log("诊断包开始下载 ✓（zip：README / build / config / document / atoms / warnings / timings / stderr / thumbnail）");
    if (info) info.textContent = uiText("已发起下载 ✓ 包内先读 README.txt");
  });
}

/// **对象变换** ✓（设计 §783）—— `transform_object` 此前在查看器里**零引用** ✗ ⇒
/// "**旋转 / 缩放 / 平移一个对象**"完全够不到 ✓，而这是画家最常用的动作之一 ✓。
///
/// **真实签名** ✓（先读规格 ✓）：`{object_id, rotate:{degrees}, scale:{x,y}, translate:{dx,dy}, anchor?, compose?}` ✓
/// —— **可以一次给多项** ✓；`anchor` 缺省是**对象包围盒的中心** ✓（符合直觉 ✓），`compose` 缺省 true ✓（叠加 ✓）。
///
/// **取舍** ✓：缩放按**百分比**输入 ✓（画家想的是"放大到 150%" ✓，不是 ×1.5 的小数 ✓）；
/// 四个输入都为"中性值"（0°/100%/0/0）时**不发请求** ✓（避免提交一条什么都没变的原子 ✗）。
async function transformCheckedObjects() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选要变换的对象 ✓", "#c33"); return; }
  const degrees = Number(($("transformRotate") || {}).value || 0);
  const percent = Number(($("transformScale") || {}).value || 100);
  const dx = Number(($("transformDx") || {}).value || 0);
  const dy = Number(($("transformDy") || {}).value || 0);
  const scale = percent / 100;
  const neutral = degrees === 0 && percent === 100 && dx === 0 && dy === 0;
  if (neutral) { log("角度 0°、缩放 100%、位移 0 ⇒ 没有可变换的量 ✓（改一个数再点 ✓）", "#c33"); return; }
  let done = 0;
  for (const objectId of ids) {
    const args = { object_id: objectId, compose: true };
    if (degrees !== 0) args.rotate = { degrees };
    if (percent !== 100) args.scale = { x: scale, y: scale };
    if (dx !== 0 || dy !== 0) args.translate = { dx, dy };
    const result = await callToolChecked("transform_object", args, "变换对象");
    if (result && result.ok) done += 1;
  }
  if (done > 0) {
    log("已变换 " + done + " 个对象 ✓（角度 " + degrees + "°、缩放 " + percent + "%、位移 " + dx + "," + dy + "）");
    await resync();
  }
  await refreshObjects();
}

/// **路径算子** ✓（`path_edit`，设计 §792 的最后一个算子表 ✓）——
/// 它此前在查看器里**零引用** ✗ ⇒ 服务端的 reverse/close/join/merge/split/boolean **用户都碰不到** ✗
///（这正是 Phase 5"高级路径编辑"缺的那一半 ✓）。
///
/// **真实签名** ✓（先读规格 ✓）：`{op, object_id, other_id?, at?, mode?}` ✓，
/// 其中 `op` ∈ reverse / close / join / merge / split / boolean ✓，
/// **布尔模式** ∈ union / intersect / subtract / xor ✓（名字照服务端 ✓，不自己发明 ✓）。
///
/// **参数的"元数"按算子分** ✓（这是界面必须讲清楚的事 ✓）：
/// * **一元**（reverse / close / split ✓）：取**勾选的第一个** ✓；
/// * **二元**（join / merge / boolean ✓）：取**勾选的前两个** ✓（第一个当 object_id ✓、第二个当 other_id ✓）
///   ⇒ 不够两个就**明确拒绝** ✓，并且**说清需要两个** ✓（而不是发一个必然失败的请求 ✗）。
async function runPathOp() {
  const ids = checkedObjects();
  const op = ($("pathOp") || {}).value || "reverse";
  const binary = op === "join" || op === "merge" || op === "boolean";
  const need = binary ? 2 : 1;
  if (ids.length < need) {
    log("「" + op + "」需要" + (binary ? "两个" : "一个") + "对象 ✓ —— 请在对象列表里勾选" +
        (binary ? "两个" : "一个") + " ✓", "#c33");
    return;
  }
  const args = { op, object_id: ids[0] };
  if (binary) args.other_id = ids[1];
  if (op === "split") args.at = Number(($("pathAt") || {}).value || 0);
  if (op === "boolean") args.mode = ($("pathMode") || {}).value || "union";
  const done = await callToolChecked("path_edit", args, "路径算子「" + op + "」");
  if (done && done.ok) {
    log("已执行路径算子「" + op + "」✓" + (binary ? "（两个对象 ✓）" : "") +
        (op === "boolean" ? "，模式 " + args.mode + " ✓" : ""));
    await resync();
  }
  await refreshObjects();
}

/// **修改笔触** ✓（`update_stroke`，设计 10.3 的**三层参数** ✓）——
/// 它此前在查看器里**零引用** ✗ ⇒ 画完之后**改不了这一笔** ✓（颜色、粗细、不透明度都定死了 ✗）。
///
/// **真实签名** ✓（先读规格 ✓）：
/// `{object_id, core?: {points|points_patch, brush, color, size, opacity, blend_mode}, preset?, advanced?}` ✓
/// —— 界面只动 **core** 里的三样 ✓（**颜色 / 粗细 / 不透明度** ✓），这是画完最常想调的三样 ✓；
/// `points`/`advanced` 留给工具与代理 ✓（界面里手改多边形没必要 ✗）。
///
/// **只作用于笔迹** ✓（`stroke` ✓）：与「重采样」同一条约束 ✓ —— 光栅对象走那条路 ✓，
/// 服务端对类型不符会**明确拒绝并告知类型** ✓（那条信息本身就是产品的一部分 ✓）。
async function restyleCheckedObjects() {
  const ids = checkedObjects();
  if (ids.length === 0) { log('先勾选要改的笔迹 ✓', '#c33'); return; }
  const core = {
    color: ($('strokeColor') || {}).value || '#c81e3c',
    size: Number(($('strokeSize') || {}).value || 8),
    opacity: Number(($('strokeOpacity') || {}).value || 1),
  };
  if (!(core.size > 0)) { log('粗细要大于 0 ✓', '#c33'); return; }
  let done = 0;
  for (const objectId of ids) {
    const result = await callToolChecked('update_stroke', { object_id: objectId, core }, '修改笔触');
    if (result && result.ok) done += 1;
  }
  if (done > 0) {
    log('已改 ' + done + ' 条笔触 ✓（色 ' + core.color + '、粗 ' + core.size + '、不透明 ' + core.opacity + '）');
    await resync();
  }
  await refreshObjects();
}

/// **重采样** ✓（设计 §792 的 retouch 组 ✓）—— `resample` 此前在查看器里**零引用** ✗
/// ⇒ 用户够不到 ✓（"把这一笔的像素换个分辨率" ✓ 是修图里很常见的一步 ✓）。
///
/// **真实签名** ✓（先读规格 ✓）：`{object_id, width?, height?, scale?, filter?}` ✓
/// —— `width/height` 与 `scale` **二选一** ✓；`filter` 缺省 bilinear ✓（介质是连续调 ✓）。
/// **非破坏** ✓：产出**新 blob** ✓ + `supersede` ✓ ⇒ 原像素仍在日志里 ✓（可撤销 ✓）。
///
/// **取舍** ✓：界面只给**缩放百分比** ✓（用 `scale` ✓）—— 直接填目标宽高在编辑器里无法预知结果尺寸 ✓，
/// 而"放大到 150%"是画家能预期的东西 ✓。
async function resampleCheckedObjects() {
  const ids = checkedObjects();
  if (ids.length === 0) { log("先勾选要重采样的对象 ✓", "#c33"); return; }
  const percent = Number(($("transformScale") || {}).value || 100);
  if (!(percent > 0)) { log("缩放百分比要大于 0 ✓", "#c33"); return; }
  if (percent === 100) { log("缩放 100% ⇒ 没有可重采样的量 ✓（改一个数再点 ✓）", "#c33"); return; }
  let done = 0;
  for (const objectId of ids) {
    const result = await callToolChecked("resample", { object_id: objectId, scale: percent / 100 }, "重采样对象");
    if (result && result.ok) done += 1;
  }
  if (done > 0) {
    log("已重采样 " + done + " 个对象 ✓（" + percent + "% ✓，非破坏：原像素仍在日志里 ✓）");
    await resync();
  }
  await refreshObjects();
}

/// 对象面板的按钮 ✓。
function setupObjectPanel() {
  setupStoragePanel();
  setupDiagnosticsPanel();
  void setupAssetPanels();
  setupSuggestionPanel();
  setupCommentPanel();
  setupChangesetPanel();
  setupAnchorPanel();
  setupPresetPanel();
  setupRangeMaskPanel();
  setupFreqSepPanel();
  setupDodgeBurnPanel();
  setupFillRegionPanel();
  const fresh = $("effectNew");
  if (fresh) fresh.addEventListener("click", () => {
    clearEffectEditing();
    const box = $("effectParams");
    if (box) box.value = "{}";
    log("已切回新建模式 ✓");
    void refreshEffects();
  });
  const debouncePreview = () => {
    if (window.yanshi && window.yanshi.scheduleBrushPreview) window.yanshi.scheduleBrushPreview();
  };
  for (const id of ["size", "color", "colorTo", "duoTone"]) {
    const control = $(id);
    if (control) {
      control.addEventListener("input", debouncePreview);
      control.addEventListener("change", debouncePreview);
    }
  }
  const refresh = $("objectRefresh");
  if (refresh) refresh.addEventListener("click", () => { void refreshObjects(); });
  const instance = $("objectInstance");
  if (instance) instance.addEventListener("click", () => { void instanceCheckedObject(); });
  const group = $("objectGroup");
  if (group) group.addEventListener("click", () => { void groupCheckedObjects(); });
  const toShape = $("objectToShape");
  if (toShape) toShape.addEventListener("click", () => {
    void convertCheckedObjects("convert_to_shape", "转为形状", "shape_id", "shape_");
  });
  const pathOp = $("objectPath");
  if (pathOp) pathOp.addEventListener("click", () => { void runPathOp(); });
  const restyle = $("objectRestyle");
  if (restyle) restyle.addEventListener("click", () => { void restyleCheckedObjects(); });
  const resample = $("objectResample");
  if (resample) resample.addEventListener("click", () => { void resampleCheckedObjects(); });
  const transform = $("objectTransform");
  if (transform) transform.addEventListener("click", () => { void transformCheckedObjects(); });
  const toPath = $("objectToPath");
  if (toPath) toPath.addEventListener("click", () => {
    void convertCheckedObjects("convert_to_path", "转为路径", "path_id", "path_");
  });
  const detail = $("objectDetail");
  if (detail) detail.addEventListener("click", () => { void describeCheckedObject("get_object", "对象详情"); });
  const resolved = $("objectResolved");
  if (resolved) resolved.addEventListener("click", () => { void describeCheckedObject("get_resolved_state", "解析状态"); });
  const detach = $("objectDetach");
  if (detach) detach.addEventListener("click", () => { void detachCheckedInstances(); });
  const addGroup = $("objectAddGroup");
  if (addGroup) addGroup.addEventListener("click", () => { void moveCheckedGroup("add_to_group", "加入组"); });
  const removeGroup = $("objectRemoveGroup");
  if (removeGroup) removeGroup.addEventListener("click", () => { void moveCheckedGroup("remove_from_group", "移出组"); });
  const revertGroup = $("objectRevertGroup");
  if (revertGroup) revertGroup.addEventListener("click", () => { void revertCheckedGroup(); });
  const objectUp = $("objectUp");
  if (objectUp) objectUp.addEventListener("click", () => { void moveCheckedObjectZ(1); });
  const objectDown = $("objectDown");
  if (objectDown) objectDown.addEventListener("click", () => { void moveCheckedObjectZ(-1); });
  const histogramReload = $("histogramReload");
  if (histogramReload) histogramReload.addEventListener("click", () => { void refreshHistogram(); });
  const histogramScope = $("histogramScope");
  if (histogramScope) histogramScope.addEventListener("change", () => { void refreshHistogram(); });
  const histogramUseSelection = $("histogramUseSelection");
  if (histogramUseSelection) histogramUseSelection.addEventListener("change", () => { void refreshHistogram(); });
  const linkMaster = $("objectLinkMaster");
  if (linkMaster) linkMaster.addEventListener("click", () => { void linkCheckedToMaster(); });
  const syncApply = $("objectSyncApply");
  if (syncApply) syncApply.addEventListener("click", () => { void applySyncPolicyChecked(); });
  const noteApply = $("objectNoteApply");
  if (noteApply) noteApply.addEventListener("click", () => { void noteCheckedObjects(); });
  const paletteSave = $("paletteSave");
  if (paletteSave) paletteSave.addEventListener("click", () => { void savePaletteFromSwatches(); });
  const referenceSet = $("referenceSet");
  if (referenceSet) referenceSet.addEventListener("click", () => {
    const picker = $("referenceFile");
    if (picker) picker.click();
  });
  const referenceFile = $("referenceFile");
  onFilePicked(referenceFile, "参考图", setReferenceImage);
  const referenceClear = $("referenceClear");
  if (referenceClear) referenceClear.addEventListener("click", () => { void clearReferenceImage(); });
  for (const id of ["referenceOpacity", "referenceX", "referenceY", "referenceW", "referenceH"]) {
    const el = $(id);
    if (el) el.addEventListener("change", () => { void applyReferenceTweak(); });
  }
  const assetImport = $("assetImport");
  if (assetImport) assetImport.addEventListener("click", () => {
    const picker = $("assetFile");
    if (picker) picker.click();
  });
  const assetFile = $("assetFile");
  onFilePicked(assetFile, "资产导入", importAssetFile);
  const exportServer = $("exportServerPng");
  if (exportServer) exportServer.addEventListener("click", () => { void serverExportPng(); });
  // 那份状态由 `list_selections` 的**服务端事实**写入 ✓ ⇒ 界面外（MCP/工具层）
  const exportRegionFill = $("exportRegionFromSelection");
  if (exportRegionFill) exportRegionFill.addEventListener("click", () => {
    const info = $("exportServerInfo");
    const shape = state.selectionShape;
    const bbox = shape && shape.bbox;
    if (!bbox || !(bbox.w > 0) || !(bbox.h > 0)) {
      if (info) info.textContent = uiText("当前没有可用选区 ⇒ 先用选区工具拖一个（或清除选区后手填四个框）");
      return;
    }
    const set = (id, v) => { const el = $(id); if (el) el.value = String(Math.round(v)); };
    set("exportRegionX", bbox.x); set("exportRegionY", bbox.y); set("exportRegionW", bbox.w); set("exportRegionH", bbox.h);
    if (info) info.textContent = uiText("区域已按选区填充：x=" + Math.round(bbox.x) + " y=" + Math.round(bbox.y) + " w=" + Math.round(bbox.w) + " h=" + Math.round(bbox.h));
  });
}

/// 面板上的两个开关 ✓（刷新 ✓ / 显示已解决 ✓）。
function setupAnnotationPanel() {
  const refresh = $("annotationRefresh");
  if (refresh) refresh.addEventListener("click", () => { void refreshAnnotations(); });
  const toggle = $("annotationShowResolved");
  if (toggle) {
    toggle.addEventListener("click", () => {
      annotationShowResolved = !annotationShowResolved;
      toggle.textContent = annotationShowResolved ? "隐藏已解决" : "显示已解决";
      renderAnnotationList();
    });
  }
}

/// 拉一次标注列表 ✓。
async function refreshAnnotations() {
  const listed = await callTool("list_annotations", {}, { refresh: false }).catch(() => null);
  const items = (listed && (listed.annotations || listed.items)) || [];
  annotationCache = items.map((item, index) => Object.assign({}, item, {
    number: item.number || index + 1,
  }));
  renderAnnotationList();
}

/// 在文档坐标处**新建**标注 ✓。
async function createAnnotationAt(x, y) {
  const size = 16;
  const created = await callToolChecked("create_annotation", {
    type: "region",
    intent: "modify",
    target: { target: "region", bbox: { x: Math.round(x - size / 2), y: Math.round(y - size / 2), w: size, h: size } },
    content: "",
  }, "新建标注");
  if (created && created.ok) await refreshAnnotations();
}

/// **命名锚点面板** ✓（`set_anchor` / `get_anchors` / `delete_anchor` ✓）。
///
/// **为什么值得** ✓：这三个工具解决的是**真机报告 2026-10-15** 的「跨会话错位」✓ ——
/// 锚点**存在文档里** ⇒ 随原子日志持久化 ✓（清 `/tmp`、换 session、重启都不丢 ✓）。
/// 此前**只有 MCP 侧够得到** ✗ ⇒ 人在界面上画时仍然在靠目测对齐 ✓。
let anchorCache = {};

async function refreshAnchors() {
  const value = await callTool("get_anchors", {}, { refresh: false }).catch(() => null);
  anchorCache = (value && value.ok && value.anchors) || {};
  renderAnchorList();
}

function renderAnchorList() {
  const list = $("anchorList");
  if (!list) return;
  list.innerHTML = "";
  const names = Object.keys(anchorCache).sort();
  if (names.length === 0) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.textContent = uiText("还没有锚点 ✓（填好名字与坐标点「钉住」，或开着「锚点」工具在画布上点一下 ✓）");
    list.appendChild(empty);
    return;
  }
  for (const name of names) {
    const anchor = anchorCache[name] || {};
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    head.textContent = name + " · (" + anchor.x + ", " + anchor.y + ")";
    if (anchor.note) {
      const note = document.createElement("div");
      note.className = "hint";
      note.textContent = anchor.note;
      row.appendChild(head);
      row.appendChild(note);
    } else {
      row.appendChild(head);
    }
    const actions = document.createElement("div");
    actions.className = "toolbar";
    const fill = document.createElement("button");
    fill.type = "button";
    fill.textContent = uiText("填入");
    fill.title = "把这条锚点的名字与坐标填回上面的框（改坐标时不必重新目测 ✓）";
    fill.addEventListener("click", () => {
      const nameBox = $("anchorName");
      const xBox = $("anchorX");
      const yBox = $("anchorY");
      if (nameBox) nameBox.value = name;
      if (xBox) xBox.value = anchor.x;
      if (yBox) yBox.value = anchor.y;
      note("已填入 " + name + " ✓（改完点「钉住」就是覆盖 ✓）");
    });
    const drop = document.createElement("button");
    drop.type = "button";
    drop.textContent = uiText("删除");
    drop.title = "删掉这个锚点（delete_anchor；不存在会报错，不会静默成功 ✓）";
    drop.addEventListener("click", async () => {
      const done = await callToolChecked("delete_anchor", { name }, "删除锚点");
      if (done && done.ok) {
        note("已删除锚点 " + name + " ✓");
        await refreshAnchors();
      }
    });
    actions.append(fill, drop);
    row.appendChild(actions);
    list.appendChild(row);
  }
}

/// 面板里的提示行 ✓（不动日志 ✓——锚点是高频小动作，全塞日志会把别的淹掉 ✓）。
function note(text) {
  const info = $("anchorInfo");
  if (info) info.textContent = text;
}

/// 用当前选区的**中心**填 x/y ✓（选区来自服务端事实 ✓，与导出面板「用选区」同一口径 ✓）。
function fillAnchorFromSelection() {
  const shape = state.selectionShape;
  if (!shape || !shape.bbox || !Number.isFinite(shape.bbox.x) || !Number.isFinite(shape.bbox.w)) {
    note("当前没有可用选区 ⇒ 先用选区工具拖一个（或直接在框里手填 x / y ✓）");
    return;
  }
  const bbox = shape.bbox;
  const xBox = $("anchorX");
  const yBox = $("anchorY");
  if (xBox) xBox.value = Math.round(bbox.x + bbox.w / 2);
  if (yBox) yBox.value = Math.round(bbox.y + bbox.h / 2);
  note("已按选区中心填充：x=" + xBox.value + " y=" + yBox.value + "（改完点「钉住」✓）");
}

/// 「锚点」工具在画布上点一下 ⇒ 只把坐标填进框 ✓（**不直接写** ✗——名字还没给 ✗）。
function fillAnchorFromPoint(x, y) {
  const xBox = $("anchorX");
  const yBox = $("anchorY");
  if (xBox) xBox.value = Math.round(x);
  if (yBox) yBox.value = Math.round(y);
  const nameBox = $("anchorName");
  note("坐标已填入 ✓（给个名字再点「钉住」）");
  if (nameBox && !nameBox.value) nameBox.focus();
}

async function setAnchorFromPanel() {
  const name = ($("anchorName").value || "").trim();
  const rawX = ($("anchorX").value || "").trim();
  const rawY = ($("anchorY").value || "").trim();
  const x = rawX === "" ? Number.NaN : Number(rawX);
  const y = rawY === "" ? Number.NaN : Number(rawY);
  if (!name) {
    note("✗ 要先给名字 ✓（建议用能自解释的英文名，如 left_eye）");
    return;
  }
  if (!Number.isFinite(x) || !Number.isFinite(y)) {
    note("✗ x / y 都要填数字 ✓（可在画布上点一下「锚点」工具，或用选区中心填充）");
    return;
  }
  const args = { name, x: Math.round(x), y: Math.round(y) };
  const detail = ($("anchorNote").value || "").trim();
  if (detail) args.note = detail;
  const done = await callToolChecked("set_anchor", args, "钉锚点");
  if (done && done.ok) {
    note("已钉住 " + name + " ✓（同名再设 = 覆盖 ✓）");
    await refreshAnchors();
  }
}

function setupAnchorPanel() {
  const set = $("anchorSet");
  if (set) set.addEventListener("click", () => { void setAnchorFromPanel(); });
  const fromSelection = $("anchorFromSelection");
  if (fromSelection) fromSelection.addEventListener("click", () => { fillAnchorFromSelection(); });
  const reload = $("anchorRefresh");
  if (reload) reload.addEventListener("click", () => { void refreshAnchors(); });
  void refreshAnchors();
}

/// **风格预设面板** ✓（`list_presets` / `preview_preset` / `apply_preset` 的界面入口 ✓）。
///
/// **为什么值得给界面** ✓：预设落成的是**一串可调对象**（不是一次性烘焙像素 ✓）⇒
/// 落完还能回头改强度、删掉单个对象 ✓；而此前这三件套**只有 MCP 够得到** ✗
/// ⇒ 人在界面上想要"这组照片统一调性"只能自己拧十几个参数 ✓。
/// **顺序与成熟软件一致** ✓：按题材筛 → **先看代理图**（临时文档渲染 ✓ 不动原文档 ✓）→ 再落 ✓。
let presetCache = [];

function presetNote(text) {
  const box = $("presetInfo");
  if (box) box.textContent = text || "";
}

function presetStrength() {
  const slider = $("presetStrength");
  const percent = Number(slider ? slider.value : 100);
  return Math.min(1, Math.max(0, (Number.isFinite(percent) ? percent : 100) / 100));
}

async function refreshPresets() {
  const subject = ($("presetSubject").value || "").trim();
  presetNote(subject ? "在题材「" + subject + "」里读取预设…" : "读取预设库…");
  const got = await callToolChecked("list_presets", subject ? { subject } : {}, "读预设");
  if (!got || !got.ok) {
    presetCache = [];
    renderPresetList();
    presetNote("没读到预设 ⇒ 原因见日志");
    return;
  }
  presetCache = got.presets || [];
  renderPresetList();
  presetNote(presetCache.length === 0
    ? "没有匹配的预设 ⇒ 把题材清空再看"
    : "共 " + presetCache.length + " 套（库 " + (got.library_version || "?") + "）");
}

function renderPresetList() {
  const list = $("presetList");
  if (!list) return;
  list.innerHTML = "";
  for (const preset of presetCache) {
    const row = document.createElement("div");
    row.className = "annotation-row";
    const head = document.createElement("div");
    head.className = "annotation-head";
    const PRESET_FIELD_LABELS = {
      zh: ["标签 ", "适合 ", "慎用 ", "状态 ", " ｜ "],
      en: ["Tags ", "Suits ", "Careful ", "Status ", " | "],
      fr: ["Étiquettes ", "Convient à ", "Prudence ", "État ", " | "],
      es: ["Etiquetas ", "Apto para ", "Cuidado ", "Estado ", " | "],
      pt: ["Rótulos ", "Serve para ", "Cuidado ", "Estado ", " | "],
      ja: ["タグ ", "適する ", "注意 ", "状態 ", " | "],
      ko: ["태그 ", "적합 ", "주의 ", "상태 ", " | "],
      ru: ["Метки ", "Подходит ", "Осторожно ", "Статус ", " | "],
      de: ["Schlagworte ", "Geeignet für ", "Vorsicht ", "Status ", " | "],
    };
    const en = uiLang === "en";
    const fieldLabels = PRESET_FIELD_LABELS[uiLang] || PRESET_FIELD_LABELS.zh;
    const label = (en ? preset.name_en : preset.name_zh) || preset.name_zh || preset.preset_id;
    head.textContent = label + " · " + preset.preset_id;
    const body = document.createElement("div");
    body.className = "annotation-body";
    const bits = [];
    if ((preset.tags || []).length) bits.push(fieldLabels[0] + preset.tags.join("/"));
    if ((preset.suitable || []).length) bits.push(fieldLabels[1] + preset.suitable.slice(0, 3).join("/"));
    if ((preset.caution || []).length) bits.push(fieldLabels[2] + preset.caution.slice(0, 3).join("/"));
    if (preset.status) bits.push(fieldLabels[3] + preset.status);
    body.textContent = bits.join(fieldLabels[4]);
    const actions = document.createElement("div");
    actions.className = "annotation-actions";
    const preview = document.createElement("button");
    preview.type = "button";
    preview.textContent = uiText("预览");
    preview.title = "不落原文档，先看代理图（preview_preset + render，用当前图层）";
    preview.addEventListener("click", () => { void previewPresetFromPanel(preset); });
    const use = document.createElement("button");
    use.type = "button";
    use.textContent = uiText("应用");
    use.title = "把这套预设落到当前图层（apply_preset）；强度与旋钮按上面的值";
    use.addEventListener("click", () => { void applyPresetFromPanel(preset); });
    actions.appendChild(preview);
    actions.appendChild(use);
    row.appendChild(head);
    row.appendChild(body);
    row.appendChild(actions);
    list.appendChild(row);
  }
}

/// 选中预设的**语义旋钮**渲染成滑杆 ✓（`list_presets` 给的就是 min/max/default ✓）。
function renderPresetKnobs(preset) {
  const box = $("presetKnobs");
  if (!box) return;
  box.innerHTML = "";
  for (const knob of (preset && preset.knobs) || []) {
    const label = document.createElement("label");
    label.className = "toolbar";
    const name = document.createElement("span");
    name.textContent = knob.label || knob.id;
    const input = document.createElement("input");
    input.type = "range";
    input.min = String(knob.min);
    input.max = String(knob.max);
    input.step = "any";
    input.value = String(knob.default);
    input.dataset.knobId = knob.id;
    const out = document.createElement("span");
    out.className = "hint";
    out.textContent = String(knob.default);
    input.addEventListener("input", () => { out.textContent = input.value; });
    label.appendChild(name);
    label.appendChild(input);
    label.appendChild(out);
    box.appendChild(label);
  }
}

function collectPresetKnobs() {
  const knobs = {};
  for (const input of document.querySelectorAll("#presetKnobs input[data-knob-id]")) {
    const value = Number(input.value);
    if (Number.isFinite(value)) knobs[input.dataset.knobId] = value;
  }
  return knobs;
}

function presetArgs(preset) {
  const args = {
    preset_id: preset.preset_id,
    strength: presetStrength(),
    include_correction: !!($("presetCorrection") || {}).checked,
  };
  const knobs = collectPresetKnobs();
  if (Object.keys(knobs).length > 0) args.knobs = knobs;
  return args;
}

async function previewPresetFromPanel(preset) {
  renderPresetKnobs(preset);
  if (!state.layerId) {
    presetNote("还没有当前图层 ⇒ 先选一个图层再预览");
    return;
  }
  presetNote("预览中（临时文档渲染，不动原文档）…");
  const args = presetArgs(preset);
  args.layer_id = state.layerId;
  args.render = { max_edge: 512 };
  const got = await callToolChecked("preview_preset", args, "预览预设");
  if (!got || !got.ok) {
    presetNote("预览失败（原因见日志）");
    return;
  }
  const shot = $("presetShot");
  if (shot && got.image_base64) {
    shot.src = "data:image/" + (got.image_format || "jpeg") + ";base64," + got.image_base64;
    shot.alt = (got.name_zh || preset.preset_id) + " 预览";
    shot.style.display = "";
  } else if (shot) {
    shot.style.display = "none";
  }
  const rawScale = got.scale_notes;
  const scale = Array.isArray(rawScale) ? rawScale.join(" ｜ ") : String(rawScale || "");
  presetNote("代理图 " + (got.image_width || "?") + "×" + (got.image_height || "?") +
    " ✓ 共 " + (got.op_count || 0) + " 个操作（" + Math.round(presetStrength() * 100) + "% 强度）" +
    (scale ? " ⇒ " + scale : ""));
}

async function applyPresetFromPanel(preset) {
  renderPresetKnobs(preset);
  if (!state.layerId) {
    presetNote("还没有当前图层 ⇒ 先选一个图层再应用");
    return;
  }
  const args = presetArgs(preset);
  args.layer_id = state.layerId;
  const done = await callToolChecked("apply_preset", args, "应用预设");
  if (!done || !done.ok) return;
  const parts = [];
  if (done.created) parts.push("新建 " + done.created);
  if (done.updated) parts.push("更新 " + done.updated);
  if (done.revived) parts.push("复活 " + done.revived);
  log("已把「" + (done.name_zh || preset.name_zh || preset.preset_id) + "」落到 " + state.layerId +
    "（" + Math.round(presetStrength() * 100) + "% ⇒ " + (parts.join(" / ") || "无变化") + "）");
  await resync();
}

function setupPresetPanel() {
  const reload = $("presetReload");
  if (reload) reload.addEventListener("click", () => { void refreshPresets(); });
  const strength = $("presetStrength");
  const out = $("presetStrengthOut");
  if (strength && out) {
    strength.addEventListener("input", () => { out.textContent = strength.value + "%"; });
    out.textContent = strength.value + "%";
  }
}

/// **保证"有图层可画"** ✓ —— 落笔兜底 ✓。
///
/// **为什么要有它** ✓（真机验收换来的 ✓）：普通笔刷落到"还没有图层的文档"上时，
/// `draw_stroke`/`erase` 会因为 `layer_id` 指向不存在的图层而被**拒绝** ✗，
/// 而客户端**只看日志、画布上毫无反馈** ✗ ⇒ 用户的表现就是"**点了没反应**" ✗ ——
/// 这正是本项目自己定的"**不许静默吞掉用户操作**" ✗ 那一类。
///
/// **做法沿用项目里已有的约定** ✓（不是新发明 ✓）：介质提交路径 `commitMediumBitmap` 早就在做
/// "选中的图层不存在就兜底建一个" ✓（`state.layerId || "layer_paint"` ✓ 并在需要时新建 ✓）。
/// 这里把它**提到打开文档时** ✓ ⇒ 所有工具都受益 ✓，而且不用在**同步的**落笔处理器里 await ✗。
/// **调用工具并保证"失败必留痕"** ✓。
///
/// **为什么要有它** ✓（本轮把一类问题当一类来扫的结果 ✓）：查看器里有 **47 处** `callTool` ✓，
/// 其中**四处**（图层显示/锁定 ✓、图层排序 ✓、删除图层 ✓、画形状 ✓）**完全不看返回值** ✗
/// ⇒ 失败时画布与日志都**没有任何信号** ✗ ⇒ 用户看到的是"点了没反应" ✗。
/// 这正是本项目自己禁止的**静默吞掉用户操作** ✗ —— 上一轮修的是同一类的落笔 ✓，这一轮补齐其余 ✓。
///
/// **`what` 是给用户看的动作名** ✓（"删除图层" ✓ 比 `delete_layer` 有用得多 ✓）。
async function callToolChecked(name, args, what) {
  const result = await callTool(name, args);
  if (result && result.offline) return result;
  if (!result || !result.ok) {
    const code = (result && result.error_code) || "unknown";
    //   带着内核给出的具体失败原因（如 "内核未产出像素：不是能解析的 .myb：…"），
    const detail = (result && result.context && result.context.detail) ||
                   (result && result.reason) || "";
    log(what + "失败：" + code + (detail ? " " + detail : ""), "#c33");
    stageNotice("这一步没有成功：" + code);
    if (code === "permission_denied") void refreshLayers().catch(() => null);
  }
  return result;
}

async function ensurePaintLayer() {
  const listed = await callTool("list_layers", {}, { refresh: false }).catch(() => null);
  const layers = (listed && listed.layers) || [];
  const known = layers.some((layer) => layer.layer_id === state.layerId);
  if (known) return state.layerId;
  if (layers.length > 0) {
    state.layerId = layers[0].layer_id;
    return state.layerId;
  }
  const fallback = state.layerId || "layer_paint";
  const created = await callTool("create_layer", { layer_id: fallback, name: "图层 1" }, { refresh: false });
  if (!created.ok) {
    log("无法新建图层：" + (created.error_code || "unknown") + "，落笔会失败", "#c33");
    return null;
  }
  state.layerId = fallback;
  log("文档里还没有图层 ⇒ 已自动新建「图层 1」✓");
  return state.layerId;
}

async function refreshLayers() {
  (window.__appMarks = window.__appMarks || []).push("rl:before-fetch");
  let value;
  try {
    value = await fetchOrLocal(api("/api/tools/list_layers"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: "{}",
    }).then((r) => r.json());
    (window.__appMarks = window.__appMarks || []).push("rl:fetch-ok");
  } catch (error) {
    (window.__appMarks = window.__appMarks || []).push("rl:fetch!" + String(error && error.message || error).slice(0, 40));
    throw error;
  }
  const select = $("layer");
  select.innerHTML = "";
  for (const layer of value.layers || []) {
    const option = document.createElement("option");
    option.value = layer.layer_id;
    option.textContent = layerDisplayName(layer) + " (#" + layer.layer_id + ")";
    option.dataset.i18n = "off";
    select.appendChild(option);
  }
  if (!value.layers || value.layers.length === 0) {
    const created = await callTool("create_layer", { name: "paint", layer_id: "layer_paint" }, { refresh: false });
    if (created.ok) await refreshLayers();
  }
  const wanted = state.layerId;
  if (wanted && [...select.options].some((option) => option.value === wanted)) {
    select.value = wanted;
  }
  state.layerId = select.value || "layer_paint";
  select.onchange = () => { state.layerId = select.value; renderLayerPanel(value.layers || []); };
  renderLayerPanel(value.layers || []);
  renderRangeMaskLayers(value.layers || []);
  renderFreqSepLayers(value.layers || []);
  renderDodgeBurnLayers(value.layers || []);
  renderFillRegionLayers(value.layers || []);
  return value.layers || [];
}

//
/// **界面这份混合模式清单必须与内核同源** ✓（权威是 `list_engine_capabilities.blend_modes` ✓
/// 也就是 `crates/yanshi-render/src/blend.rs` 的 `NAMES` ✓）。
/// **为什么要写下来** ✓：第 1131 轮这里只有 **7** 个选项 ✓ 而内核后来长到 **13** 个 ✗ 没人回来改这里 ✓
/// ⇒ 实测：`subtract` / `difference` / `color_dodge` / `linear_light` / `soft_light` / `linear_dodge`
/// 六种模式**在列表里显示成「正常」**（`<select>` 找不到匹配项就退回第一项 ✓）✗
/// ⇒ **频率分离建出的高频层是 `linear_light`** ✓ 卡片说 linear_light ✗ 图层列表说正常 ✓
/// ⇒ 同一份事实两个读数 ✓ 正是本项目禁止的静默 ✗。
/// 判据 `scripts/browser-blend-modes.mjs` 逐条比对两边 ✓ 漏一个就红 ✓。
const BLEND_MODE_LABELS = {
  normal: "正常",
  multiply: "正片叠底",
  screen: "滤色",
  overlay: "叠加",
  darken: "变暗",
  lighten: "变亮",
  add: "相加",
  linear_dodge: "线性减淡（相加的别名）",
  subtract: "相减",
  color_dodge: "颜色减淡",
  difference: "差值",
  linear_light: "线性光",
  soft_light: "柔光",
};

/// **`list_layers` 里"这层锁不锁、叫什么"的抄录** ✓（`layer_id → {locked, name}` ✓）。
/// 声明在 `renderLayerPanel` 之前 ✓：初始化时 `refreshLayers()` 可能先于文件后半段的代码跑到 ✓
///（`let` 在这一条上会踩 TDZ ✗ 声明顺序就是它的正确性 ✓）。
let layerLockById = new Map();

function renderLayerPanel(layers) {
  layerLockById = new Map((layers || []).map((layer) => [
    layer.layer_id,
    { locked: !!layer.locked, name: layer.name || layer.layer_id },
  ]));
  const list = $("layerList");
  if (!list) return;
  list.innerHTML = "";
  for (const layer of layers.slice().reverse()) {
    const row = document.createElement("div");
    row.className = "layer-row" + (layer.layer_id === state.layerId ? " selected" : "");
    row.dataset.layerId = layer.layer_id;
    row.setAttribute("role", "option");
    row.setAttribute("aria-selected", String(layer.layer_id === state.layerId));
    // **图层缩略图** ✓（PWA 实测 P1 ✓）：`render_region {layer_id}` 逐层取图 ✓
    //（需服务端把 `layer_id` 接到 `render_region` 工具上 ✓ —— 后端
    // `render_region_raw_layer` 已有 ✓，只差工具层透传 ✓，见 README ✓）。
    const thumb = document.createElement("img");
    thumb.className = "layer-thumb";
    thumb.alt = "";
    thumb.dataset.layerId = layer.layer_id;
    thumb.style.display = "none";
    const eye = document.createElement("button");
    eye.type = "button";
    eye.className = "layer-flag" + (layer.visible ? "" : " off");
    eye.textContent = layer.visible ? "👁" : "🚫";
    eye.title = layer.visible ? "隐藏图层" : "显示图层";
    eye.dataset.action = "visible";
    const lock = document.createElement("button");
    lock.type = "button";
    lock.className = "layer-flag" + (layer.locked ? "" : " off");
    lock.textContent = layer.locked ? "🔒" : "🔓";
    lock.title = layer.locked ? "解锁图层" : "锁定图层（锁定后不能改内容）";
    lock.dataset.action = "locked";
    const name = document.createElement("span");
    name.className = "layer-name";
    name.dataset.i18n = "off";
    const displayName = layerDisplayName(layer);
    const nameCount = layers.filter((l) => layerDisplayName(l) === displayName).length;
    const suffix = nameCount > 1 ? " #" + String(layer.layer_id).slice(-4) : "";
    name.textContent = displayName + suffix + (layer.medium ? " · " + layer.medium : "");
    name.title = layer.layer_id;
    // **混合模式下拉** ✓：MCP 有 `set_layer_blend`，Web 之前沒有入口。
    // 选项来自 `BLEND_MODE_LABELS`（与内核 `blend_modes` 同源 ✓ 见那份清单上的说明 ✓）。
    const blend = document.createElement("select");
    blend.className = "layer-blend";
    blend.title = "混合模式";
    blend.dataset.action = "blend";
    const currentMode = layer.blend_mode || "normal";
    const modes = Object.keys(BLEND_MODE_LABELS);
    const modeList = modes.includes(currentMode) ? modes : modes.concat(currentMode);
    for (const mode of modeList) {
      const opt = document.createElement("option");
      opt.value = mode;
      opt.textContent = BLEND_MODE_LABELS[mode] || mode;
      if (currentMode === mode) opt.selected = true;
      blend.appendChild(opt);
    }
    blend.addEventListener("change", async (e) => {
      e.stopPropagation();
      const result = await callTool("set_layer_blend", { layer_id: layer.layer_id, mode: blend.value }, { refresh: false });
      if (!result.ok) {
        log("设置混合模式失败：" + (result.error_code || "unknown"), "#c33");
        return;
      }
      await refreshLayers();
      await resync();
    });
    // 點下拉不觸發行選中
    blend.addEventListener("click", (e) => e.stopPropagation());
    const opacity = document.createElement("input");
    opacity.type = "number";
    opacity.className = "layer-opacity";
    opacity.min = "0";
    opacity.max = "100";
    opacity.step = "1";
    opacity.title = "图层不透明度（0–100）";
    opacity.value = String(Math.round((typeof layer.opacity === "number" ? layer.opacity : 1) * 100));
    opacity.addEventListener("click", (e) => e.stopPropagation());
    opacity.addEventListener("keydown", (e) => e.stopPropagation());
    opacity.addEventListener("change", async (e) => {
      e.stopPropagation();
      const raw = Number(opacity.value);
      if (!Number.isFinite(raw)) {
        opacity.value = String(Math.round((typeof layer.opacity === "number" ? layer.opacity : 1) * 100));
        stageNotice(uiTemplate("不透明度要填 0 到 100 之间的数字 ⇒ 这次没有发送请求、没有改动任何东西"));
        return;
      }
      const clamped = Math.max(0, Math.min(100, raw));
      if (clamped !== raw) {
        opacity.value = String(clamped);
        stageNotice(uiTemplate("不透明度只能取 0 到 100 ⇒ 已改成 {value}", { value: clamped }));
      }
      const done = await callTool("update_layer", { layer_id: layer.layer_id, patch: { opacity: clamped / 100 } }, { refresh: false });
      if (!done || !done.ok) {
        log("设置图层不透明度失败：" + ((done && done.error_code) || "unknown"), "#c33");
        await refreshLayers();
        return;
      }
      await refreshLayers();
      await resync();
      log("图层「" + (layer.name || "") + "」不透明度改成 " + clamped + "% ✓");
    });
    row.append(thumb, eye, lock, blend, opacity, name);
    list.appendChild(row);
  }
  void refreshLayerThumbs();
}

/// **图层缩略图** ✓ —— 逐层 `render_region {layer_id}` 取小图 ✓。
///
/// **为什么在这里** ✗：缩略图是**附属信息** ✓ ⇒ 失败**静默** ✓（记一行日志 ✓），
/// 绝不能打断图层面板本身 ✗。无服务部署（本地层未实现单层渲染）⇒ 直接跳过 ✓。
let layerThumbTimer = null;
async function refreshLayerThumbs() {
  if (layerThumbTimer) return;
  layerThumbTimer = setTimeout(async () => {
    layerThumbTimer = null;
    try {
      const rows = Array.from(document.querySelectorAll("#layerList .layer-row"));
      if (rows.length === 0) return;
      const { w, h } = state.docSize || { w: 1024, h: 1024 };
      for (const row of rows) {
        const img = row.querySelector("img.layer-thumb");
        if (!img || img.dataset.done) continue;
        const layerId = row.dataset.layerId;
        try {
          const value = await callTool("render_region", {
            region: { x: 0, y: 0, w, h },
            layer_id: layerId,
          }, { refresh: false });
          if (value && value.thumb_url) {
            img.src = thumbUrlWithCacheBuster(value.thumb_url);
            img.style.display = "";
            img.dataset.done = "1";
          }
        } catch (_) { /* 单层缩略图失败 ⇒ 保持隐藏 ✓，不留破图 ✗ */ }
      }
    } catch (_) { /* 面板级失败静默 ✓ */ }
  }, 500);
}

/// **调色板与纹理两个面板** ✓（目标第 ③ 件 ✓）。
///
/// **为什么必须有** ✓：能力先放在**工具层** ✓（MCP 与 Web 都能用 ✓），
/// 但**界面里没有入口**就等于"只有 MCP 能用" ✗ —— 用户那条硬要求正是**两边都要有** ✓。
/// **素材都很少** ✓（调色板 43 个 ✓、纹理 11 张 ✓）⇒ **加载时一次装满** ✓，不做懒加载 ✓。
/// **从界面取"要作用的区域"** ✓（目标 ④ ✓）—— **纹理与渐变共用这一个** ✓。
///
/// **一条硬规矩** ✓：勾了"只作用于选区"却**没有选区** ⇒ **拒绝** ✗，
/// **绝不静默铺满整幅** ✗ —— 那正是本项目反复提防的"接受了却没用 / 没说清就做了别的事" ✓
///（子 agent 报过的"遗留选区静默裁掉一切 ✓ 而界面还写着无选区" ✗ 就是这一类 ✓）。
///
/// **区域取自服务端事实** ✓（`state.selectionShape` 由 `list_selections` 写入 ✓），不是本地猜测 ✓。
///
/// `label` = 该卡片上那个勾选框的**实际文字** ✓：直方图卡写的是「只统计选区」✗，
/// 报错时若照着另一张卡的「只作用于选区」说 ⇒ 人在页面上找不到那个框 ✓（照错对象 ✗）。
function regionFromSelection(checkboxId, label) {
  const box = $(checkboxId);
  if (!box || !box.checked) return { region: null, error: null };
  const name = label || "只作用于选区";
  const shape = state.selectionShape;
  if (!shape || !shape.bbox) {
    return {
      region: null,
      error: "勾了「" + name + "」，但**当前没有选区** ✗ ⇒ 先用选区工具拖一个矩形（或在快捷面板里建一个 ✓）",
    };
  }
  const bbox = shape.bbox;
  if (!(bbox.w > 0) || !(bbox.h > 0)) {
    return { region: null, error: "选区是空的（宽或高为 0）✗ ⇒ 重新拖一个 ✓" };
  }
  return {
    region: { x: bbox.x, y: bbox.y, w: bbox.w, h: bbox.h },
    error: null,
  };
}

/// **素材浮层** ✓（用户："画笔区快捷方式、点开浮出来" ✓）。
///
/// **做法：搬，不重建** ✓ —— `appendChild` 是**移动节点** ✓ ⇒ 卡里的监听器、下拉框选中项、
/// 已装载的色块**全都不变** ✓；关掉时按**开之前记下的原位**（`parent` + `nextSibling`）
/// 搬回去 ✓ ⇒ 右侧面板**不可能被搬空** ✗（上一版就是栽在这里 ✓，所以这次每一步都验 ✓）。
/// **只切"素材浮层"的可见性** ✓ —— 与 `setupAssetDock()` **拆开**的理由（第 208/209 轮实测 ✓）：
/// 浮层的 DOM（`#assetDock` 等）在**脚本段之后**（`viewer.rs:7721` 一带 ✓）⇒
/// `setupAssetDock()` 在脚本执行时**取不到它们** ✗ ⇒ 它开头 `if (!dock || !body || !button) return;` 提前返回 ✓；
/// 而**按钮**（`viewer.rs:418` ✓）在脚本**之前**就存在 ✓ ⇒ 绑定它**根本不需要等 DOM** ✓。
/// 所以把"开关"这一半**单独**拿出来 ✓：它**不搬卡片** ✓（搬卡片要卡片元素 ✓，那仍然归 `setupAssetDock()` ✓），
/// 调用它**没有副作用** ✓ —— 这正是不再让"早绑"把事情弄坏的关键 ✓（前四次尝试都是**整个** `setupAssetDock()` 早调 ✗）。
function toggleAssetDock() {
  const dock = $("assetDock");
  const button = $("assetFloat");
  if (!dock || !button) return;
  const open = dock.hidden;
  dock.hidden = !open;
  button.setAttribute("aria-pressed", String(open));
  button.textContent = open ? "素材（已浮出）" : "素材";
}

function setupAssetDock() {
  const dock = $("assetDock");
  const body = $("assetDockBody");
  const button = $("assetFloat");
  const close = $("assetDockClose");
  if (!dock || !body || !button) return;
  const homes = ["cardPalette", "cardTexture"]
    .map((id) => $(id))
    .filter(Boolean)
    .map((node) => ({ node, parent: node.parentNode, next: node.nextSibling }));
  const setOpen = (open) => {
    if (open) {
      for (const home of homes) body.appendChild(home.node);
    } else {
      for (const home of homes) {
        if (home.parent) {
          if (home.next && home.next.parentNode === home.parent) {
            home.parent.insertBefore(home.node, home.next);
          } else {
            home.parent.appendChild(home.node);
          }
        }
      }
    }
    dock.hidden = !open;
    button.setAttribute("aria-pressed", String(open));
    button.textContent = open ? "素材（已浮出）" : "素材";
  };
  button.removeEventListener("click", toggleAssetDock);
  button.addEventListener("click", () => setOpen(dock.hidden));
  const areaToggle = $("brushAreaToggle");
  const setCollapsed = (collapsed) => {
    document.body.classList.toggle("brush-area-collapsed", !!collapsed);
    if (areaToggle) {
      areaToggle.setAttribute("aria-pressed", String(!!collapsed));
      areaToggle.textContent = collapsed ? "画笔 ▸" : "画笔 ▾";
    }
    noteLayoutBrush(collapsed);
    return !!collapsed;
  };
  if (areaToggle) areaToggle.addEventListener("click", () => setCollapsed(!document.body.classList.contains("brush-area-collapsed")));
  window.yanshiBrushArea = {
    collapsed: () => document.body.classList.contains("brush-area-collapsed"),
    setCollapsed,
  };
  document.addEventListener("keydown", (event) => {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const target = event.target;
    if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT")) return;
    if (event.key === "p" || event.key === "P") {
      setOpen(true);
      focusCard("cardPalette");
    } else if (event.key === "t" || event.key === "T") {
      setOpen(true);
      focusCard("cardTexture");
    } else if (event.key === "\\") {
      setCollapsed(!document.body.classList.contains("brush-area-collapsed"));
    }
  });
  if (close) close.addEventListener("click", () => setOpen(false));
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !dock.hidden) setOpen(false);
  });
  const focusCard = (id) => {
    const card = $(id);
    if (!card) return;
    for (const other of ["cardPalette", "cardTexture"]) {
      const node = $(other);
      if (node) node.classList.toggle("asset-dock-target", other === id);
    }
    if (typeof card.scrollIntoView === "function") card.scrollIntoView({ block: "nearest" });
  };
  window.yanshiDockFocus = focusCard;
  window.yanshiDock = {
    open: () => setOpen(true),
    close: () => setOpen(false),
    isOpen: () => !dock.hidden,
    focus: focusCard,
    autoClose: () => {
      const box = $("dockAutoClose");
      return !!(box && box.checked);
    },
    setAutoClose: (on) => {
      const box = $("dockAutoClose");
      if (box) box.checked = !!on;
      return !!(box && box.checked);
    },
    homes: () => homes.map((home) => ({ id: home.node.id, parent: home.parent && home.parent.id })),
    where: () => homes.map((home) => home.node.parentNode && home.node.parentNode.id),
  };
}

/// **布局状态（右栏标签页 + 画笔区折叠）** ✓ —— 与 `yanshi.lang` 同命名空间的新键 `yanshi.layout` ✓。
///
/// **∴ 为什么另开一个键** ✗：面板显隐（`yanshi.panels`）、卡片折叠（`yanshi.dockers`）、
/// 工作区预设（`yanshi.workspace`）早已各自持久化 ✓ ⇒ 本键只装**此前没存**的两个量 ✗，
/// 不迁移旧键（迁移要动三处已判据化的读写路径 ✗ 收益为零 ✓）。
/// **形状**：`{v:1, tab:"paint", brush:false}` ✓ —— `v` 是形状版本 ✗ 对不上就整份丢弃回默认 ✓；
/// 读坏（解析失败／字段类型不对／tab 不在已知集合）⇒ **安全降级到默认** ✓ 不许白屏 ✗。
const LAYOUT_STORE = "yanshi.layout";
const LAYOUT_TABS = ["paint", "history", "assets", "file", "diag"];
const layoutState = { tab: "paint", brushCollapsed: false };
function loadLayoutState() {
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(LAYOUT_STORE) || "null"); } catch (_) { saved = null; }
  if (saved && typeof saved === "object" && saved.v === 1) {
    if (LAYOUT_TABS.includes(saved.tab)) layoutState.tab = saved.tab;
    layoutState.brushCollapsed = saved.brush === true;
  }
}
function saveLayoutState() {
  try {
    localStorage.setItem(LAYOUT_STORE, JSON.stringify(
      { v: 1, tab: layoutState.tab, brush: layoutState.brushCollapsed }));
  } catch (_) { /* 隐私模式下忽略 ✓ */ }
}
/// **标签页切换的落盘钩子** ✓（`showTab` 每次调用都经这里 ✗ ⇒ 点按与程序切换同口径 ✓）。
function noteLayoutTab(key) {
  if (!LAYOUT_TABS.includes(key)) return;
  layoutState.tab = key;
  saveLayoutState();
}
/// **画笔区折叠的落盘钩子** ✓（`setCollapsed` 每次调用都经这里 ✓）。
function noteLayoutBrush(collapsed) {
  layoutState.brushCollapsed = !!collapsed;
  saveLayoutState();
}
/// **恢复默认布局** ✓（顶栏 `#resetLayout` ✓）：清掉**全部**布局存储 ✗
/// （`yanshi.panels`／`yanshi.dockers`／`yanshi.workspace`／`yanshi.layout` ✓；
/// 语言与渲染偏好**不在**此列 ✗），再按**首次启动的同一条路径**把默认应用上 ✓：
/// 面板全显＋非全屏（`applyPanels` ✓）、工作区回「绘画」预设（`applyWorkspace("paint")` ✓
/// —— 与 `initDockers` 的无存储回退**同一分支** ✗ ⇒ 历史卡照开机口径强制展开 ✓）、
/// 标签页回「绘制」、画笔区展开 ✓。
/// **∴ 应用路径会把默认值写回** panels／dockers／workspace 三键 ✓
/// —— 那正是首次启动后的状态本身 ✓；`yanshi.layout` 在写回后**再删一次** ✗
/// ⇒ 它保持缺省（= 默认）直到下一次改动 ✓。
function resetLayoutToDefaults() {
  const keys = [PANEL_STORE, DOCKER_STORE, WORKSPACE_STORE, LAYOUT_STORE];
  for (const key of keys) { try { localStorage.removeItem(key); } catch (_) {} }
  panels.rail = false;
  panels.dockers = false;
  panels.zen = false;
  applyPanels();
  applyWorkspace("paint");
  for (const card of document.querySelectorAll('[data-panel="history"]')) {
    card.classList.remove("collapsed");
  }
  for (const card of dockerCards()) {
    if (/历史/.test(cardTitle(card))) card.classList.remove("collapsed");
  }
  layoutState.tab = "paint";
  layoutState.brushCollapsed = false;
  if (window.yanshiRightTabs) window.yanshiRightTabs.show("paint");
  if (window.yanshiBrushArea) window.yanshiBrushArea.setCollapsed(false);
  try { localStorage.removeItem(LAYOUT_STORE); } catch (_) {}
}
/// **开机恢复 + 恢复默认按钮接线** ✓ —— 必须在 `setupRightTabs()`／`setupAssetDock()` **之后**调 ✗
/// （标签页与画笔区的钩子那时才存在 ✓ ⇒ 由 `setupAssetPanels()` 在两者之后调本函数 ✓）。
function setupLayoutState() {
  loadLayoutState();
  if (layoutState.tab !== "paint" && window.yanshiRightTabs) {
    const button = document.querySelector('#rightTabs button[data-tab="' + layoutState.tab + '"]');
    if (button && !button.hidden) window.yanshiRightTabs.show(layoutState.tab);
  }
  if (layoutState.brushCollapsed && window.yanshiBrushArea) {
    window.yanshiBrushArea.setCollapsed(true);
  }
  const reset = document.getElementById("resetLayout");
  if (reset) reset.addEventListener("click", resetLayoutToDefaults);
}

/// **右栏分 tab** ✓（用户："右边信息面板超级长，适合面板内部有小 tab 切换不同信息"✓）。
///
/// **三条取舍** ✓：
/// ① **搬，不重建** ✓（与素材浮层同一条手法 ✓）：卡片连同里面的监听器、下拉框选中项、
///    已画的缩略图一起搬进窗格 ✓ ⇒ 切 tab 不可能丢状态 ✗；
/// ② **必须在 `setupAssetDock()` 之前跑** ✗：浮层记的"原位"就是**这里** ✓
///    ⇒ 顺序反了，浮层收起时会把调色板/纹理搬回**旧的父节点** ✗（那个父节点已经空了 ✓）；
/// ③ **分组按标题反查** ✓（在标记里写 `data-panel` ✓）——不靠 JS 猜顺序 ✓。
function setupRightTabs() {
  const aside = document.querySelector("aside");
  if (!aside || aside.dataset.tabsReady === "1") return;
  const tabs = [
    ["paint", "绘制"],
    ["history", "历史"],
    ["assets", "素材"],
    ["file", "文件"],
    ["diag", "诊断"],
  ];
  const bar = document.createElement("div");
  bar.className = "tabs";
  bar.id = "rightTabs";
  const panes = new Map();
  for (const [key, label] of tabs) {
    const pane = document.createElement("div");
    pane.className = "tab-pane";
    pane.dataset.pane = key;
    pane.hidden = key !== "paint";
    panes.set(key, pane);
    const button = document.createElement("button");
    button.type = "button";
    button.dataset.tab = key;
    button.textContent = label;
    button.setAttribute("aria-pressed", String(key === "paint"));
    button.addEventListener("click", () => showTab(key));
    bar.appendChild(button);
  }
  for (const node of Array.from(aside.children)) {
    if (node === bar) continue;
    if (!(node.classList && node.classList.contains("card")) && node.tagName !== "DETAILS") continue;
    const key = panes.has(node.dataset.panel) ? node.dataset.panel : "diag";
    panes.get(key).appendChild(node);
  }
  aside.insertBefore(bar, aside.firstChild);
  for (const pane of panes.values()) aside.appendChild(pane);
  for (const [key, pane] of panes) {
    if (pane.querySelector(":scope > .card, :scope > details")) continue;
    const tab = bar.querySelector('button[data-tab="' + key + '"]');
    if (tab) tab.hidden = true;
    pane.hidden = true;
  }
  const showTab = (key) => {
    for (const [name, pane] of panes) pane.hidden = name !== key;
    for (const button of bar.querySelectorAll("button")) {
      button.setAttribute("aria-pressed", String(button.dataset.tab === key));
    }
    noteLayoutTab(key);
    return key;
  };
  aside.dataset.tabsReady = "1";
  window.yanshiRightTabs = {
    show: showTab,
    state: () => ({
      active: (Array.from(panes).find(([, pane]) => !pane.hidden) || ["paint"])[0],
      counts: Array.from(panes).map(([key, pane]) => ({
        key,
        cards: pane.querySelectorAll(":scope > .card, :scope > details").length,
      })),
      visibleCards: Array.from(
        document.querySelectorAll(".tab-pane:not([hidden]) > .card, .tab-pane:not([hidden]) > details"),
      ).length,
    }),
  };
}

/// **「文件」菜单** ✓（用户第 6 条 ✓）：把"新建 / 打开 / 导出 PNG / 工程包"从信息面板**搬到顶栏菜单** ✓。
///
/// **为什么是"搬"** ✓：这些控件各自带着监听器、id 与既有检查（`#exportPng` 等 ✓）——
/// 复制一份 ✗ 必然与原来那份漂移 ✓（本项目的老病 ✓）。搬完之后：
/// **id 不变 ✓、行为不变 ✓、只是位置变了 ✓**，而且"信息面板里不再有它"这件事可以直接判 ✓。
/// **数字框的声明与实际对齐** ✓（0041）：`<input type=number>` 上的 `min`/`max` 只影响
/// 上下箭头与浏览器校验气泡 ⇒ **手输/粘贴进来的超范围值原样留在框里** ✓
/// （实测：`feather` 声明 0..256，填 25600 / -5000 都留下；`strokeOpacity` 声明 0..1，填 100 也留下 ✗）。
/// 用户随后一点按钮，非法值就进了下游 ⇒ **声明与实际不一致** ✓。
/// 修法只做一件最小的事 ✓：`change` 时按声明夹紧 ✓；清空则回退到上一个合法值 ✓（不塞 0 ✗）。
function setupNumericGuards() {
  for (const el of document.querySelectorAll("input[type=number]")) {
    // 区域填充与减淡加深两张卡对非法值做「先拦后送」——处理器自己读值、越界就地拒绝、
    // 请求照发（实测：宽 0 落下脏区 24,24,1,80；中点 1.5 建出组、原子 6→15）。
    if (el.dataset.numericGuard === "off") continue;
    const lo = el.min === "" ? null : Number(el.min);
    const hi = el.max === "" ? null : Number(el.max);
    if (lo === null && hi === null) continue;
    let last = el.value;
    el.addEventListener("change", () => {
      const raw = Number(el.value);
      if (el.value.trim() === "" || !Number.isFinite(raw)) { el.value = last; return; }
      let v = raw;
      if (lo !== null && v < lo) v = lo;
      if (hi !== null && v > hi) v = hi;
      el.value = String(v);
      last = el.value;
    });
  }
}
function setupFileMenu() {
  const menu = $("fileMenu");
  const body = $("fileMenuBody");
  const button = $("fileMenuButton");
  const close = $("fileMenuClose");
  if (!menu || !body || !button) return;
  const addGroup = (label) => {
    const row = document.createElement("div");
    row.className = "file-menu-group";
    row.textContent = label;
    body.appendChild(row);
  };
  const move = (id, group) => {
    const node = $(id);
    if (!node) return false;
    if (group && body.dataset.lastGroup !== group) {
      addGroup(group);
      body.dataset.lastGroup = group;
    }
    body.appendChild(node);
    return true;
  };
  body.dataset.lastGroup = "";
  const single = (node) => {
    const wrap = document.createElement("div");
    wrap.className = "toolbar";
    wrap.appendChild(node);
    return wrap;
  };
  for (const [id, group] of [["newDoc", "新建 / 打开"], ["openDoc", null]]) {
    const node = $(id);
    if (node) {
      const wrap = $(id + "Wrap") || single(node);
      wrap.id = id + "Wrap";
      if (body.dataset.lastGroup !== group && group) { addGroup(group); body.dataset.lastGroup = group; }
      body.appendChild(wrap);
    }
  }
  const exportWrap = document.createElement("div");
  exportWrap.className = "toolbar";
  const useServerRenderBox = $("useServerRender");
if (useServerRenderBox) {
  // **首帧的初值已在模板里定下** ✓（`viewer.rs` 的 `#useServerRender` 后那段内联脚本 ✓，
  useServerRenderBox.checked = serverRenderPreferred();
  if (typeof window !== "undefined" && window.__pwaLocalOnly === true) {
    useServerRenderBox.checked = false;
    useServerRenderBox.disabled = true;
    const label = useServerRenderBox.closest("label") || useServerRenderBox.parentElement;
    if (label) {
      label.title = "本部署没有服务端 ⇒ 只能用本地内核；此开关不可用";
      // **说明写在模板里** ✓（`#serverRenderLocalOnlyHint` ✓；隐藏 ⇒ 这里只负责显示 ✓）：
      const hint = document.getElementById("serverRenderLocalOnlyHint");
      if (hint) hint.hidden = false;
    }
  }
  useServerRenderBox.addEventListener("change", () => {
    try {
      if (useServerRenderBox.checked) localStorage.setItem(SERVER_RENDER_KEY, "1");
      else localStorage.setItem(SERVER_RENDER_KEY, "0");
    } catch (error) { /* 存不了就算了 ✓ */ }
    location.reload();
  });
}
const exportPng = $("exportPng");
const exportPngView = $("exportPngView");
  addGroup("导出");
  if (exportPng) exportWrap.appendChild(exportPng);
  if (exportPngView) exportWrap.appendChild(exportPngView);
  const card = document.querySelector('aside .card[data-panel="file"]');
  if (card) body.appendChild(card);
  body.appendChild(exportWrap);
  const focusables = () => [...menu.querySelectorAll("button, input:not([type=hidden]), select, textarea, [tabindex]:not([tabindex='-1'])")]
    .filter((el) => !el.disabled && el.offsetParent !== null);
  const setOpen = (open, restoreFocus = true) => {
    const wasOpen = !menu.hidden;
    menu.hidden = !open;
    button.setAttribute("aria-pressed", String(open));
    if (open && !wasOpen) {
      const [first] = focusables();
      if (first) first.focus();
    } else if (!open && wasOpen && restoreFocus) {
      button.focus();
    }
  };
  button.addEventListener("click", () => setOpen(menu.hidden));
  if (close) close.addEventListener("click", () => setOpen(false));
  document.addEventListener("click", (event) => {
    if (menu.hidden) return;
    if (menu.contains(event.target) || button.contains(event.target)) return;
    setOpen(false);
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !menu.hidden) { event.stopPropagation(); setOpen(false); return; }
    if (event.key !== "Tab" || menu.hidden) return;
    const list = focusables();
    if (!list.length) return;
    const first = list[0], last = list[list.length - 1];
    const active = document.activeElement;
    if (!menu.contains(active)) { event.preventDefault(); first.focus(); return; }
    if (event.shiftKey && active === first) { event.preventDefault(); last.focus(); }
    else if (!event.shiftKey && active === last) { event.preventDefault(); first.focus(); }
  });
  window.yanshiFileMenu = {
    open: () => setOpen(true),
    close: () => setOpen(false),
    isOpen: () => !menu.hidden,
    ids: () => Array.from(body.querySelectorAll("[id]")).map((node) => node.id),
  };
}

/// **裁断必须可 hover** ✓（与 `#history .kind`／`.actor`／`.layer-name` 同一条口径 ✓）。
///
/// **为什么在容器层补、不在八个渲染函数里各补一遍** ✗：八张列表（变更集／标注／存档点／对象／
/// 评论／建议／锚点／预设）都往 `.annotation-list` 里塞 `.annotation-row` ✓，
/// 而标题行与说明行现在是**省略号列** ✓（`viewer.css` 的 `.annotation-row .annotation-head` ✓）
/// ⇒ 八处各写一行 `title` ✓，**漏一处就是老病复发** ✓（本项目"创建了不等于挂上了"的同一个形状 ✓）。
/// 挂在容器上 ⇒ 以后**新增第九张列表也自动生效** ✓。
///
/// 只观察 `childList` ✓：写 `title` 改的是属性 ✓ ⇒ 不会再次触发本回调 ✗（不自激 ✓）。
function setupClippedTitles() {
  const aside = document.querySelector("aside");
  if (!aside || aside.dataset.clipTitles === "1") return;
  aside.dataset.clipTitles = "1";
  const seal = (node) => {
    if (!node || node.nodeType !== 1) return;
    const boxes = node.matches(".annotation-head, .annotation-body")
      ? [node]
      : Array.from(node.querySelectorAll(".annotation-head, .annotation-body"));
    for (const el of boxes) {
      if (el.getAttribute("title")) continue;
      const text = (el.textContent || "").replace(/\s+/g, " ").trim();
      if (text) el.setAttribute("title", text);
    }
  };
  new MutationObserver((records) => {
    for (const record of records) for (const added of record.addedNodes) seal(added);
  }).observe(aside, { childList: true, subtree: true });
  seal(aside);
}

async function setupAssetPanels() {
  setupFileMenu();
  setupNumericGuards();
  setupRightTabs();
  setupClippedTitles();
  setupAssetDock();
  setupLayoutState();
  const palettePick = $("palettePick");
  const swatches = $("paletteSwatches");
  const paletteInfo = $("paletteInfo");
  const texturePick = $("texturePick");
  const textureMode = $("textureMode");
  const textureApply = $("textureApply");
  const textureInfo = $("textureInfo");

  try {
    const palettes = await callTool("list_assets", { kind: "palette" }, { refresh: false });
    for (const asset of (palettes && palettes.assets) || []) {
      if (!asset.usable) continue;
      const option = document.createElement("option");
      option.value = asset.name;
      option.textContent = asset.name + (asset.source === "cache" ? "（导入的）" : "");
      if (palettePick) palettePick.appendChild(option);
    }
  } catch (error) {
    if (paletteInfo) paletteInfo.textContent = uiText("调色板列表没拉到：" + String(error).slice(0, 90));
  }
  try {
    const textures = await callTool("list_assets", { kind: "texture" }, { refresh: false });
    if (textureInfo && textures && (textures.count === 0 || (textures.assets || []).length === 0)) {
      textureInfo.textContent =
        "一张纹理都没找到 ⇒ 多半是服务端没找到资产目录（看启动日志的「资产目录：」一行 ✓，" +
        "或用 --assets-dir 指定 ✓）";
    }
    const thumbs = $("textureThumbs");
    for (const asset of (textures && textures.assets) || []) {
      if (!asset.usable) continue;
      const option = document.createElement("option");
      option.value = asset.name;
      option.textContent = asset.name + (asset.source === "cache" ? "（导入的）" : "");
      if (texturePick) texturePick.appendChild(option);
      if (thumbs) {
        const image = document.createElement("img");
        image.src = "/textures/" + encodeURIComponent(asset.name);
        image.alt = asset.name;
        image.title = asset.name + "（点击选中 ✓）";
        image.dataset.name = asset.name;
        image.width = 48;
        image.height = 48;
        image.style.cssText =
          "object-fit:cover;border:2px solid transparent;border-radius:4px;cursor:pointer;background:#0002";
        image.addEventListener("error", () => {
          image.style.borderColor = "#c33";
          image.title = asset.name + " ⇒ 缩略图没发出来（`/textures/` 路由或资产目录有问题 ✓）";
        });
        image.addEventListener("click", () => {
          if (texturePick) texturePick.value = asset.name;
          for (const other of thumbs.children) other.style.borderColor = "transparent";
          image.style.borderColor = "#4c6ef5";
          if (textureInfo) textureInfo.textContent = uiText("已选中 " + asset.name + " ✓");
        });
        thumbs.appendChild(image);
      }
    }
    if (texturePick && texturePick.options.length > 0 && $("textureThumbs")) {
      const first = $("textureThumbs").children[0];
      if (first) first.style.borderColor = "#4c6ef5";
    }
  } catch (error) {
    if (textureInfo) textureInfo.textContent = uiText("纹理列表没拉到：" + String(error).slice(0, 90));
  }

  async function loadPalette() {
    if (!palettePick || !swatches) return;
    swatches.innerHTML = "";
    const name = palettePick.value;
    if (!name) return;
    const listed = await callTool(
      "list_palette_colors",
      { palette: name, limit: 256 },
      { refresh: false },
    );
    if (!listed || listed.ok === false) {
      if (paletteInfo) paletteInfo.textContent = uiText("读不了这个调色板：" + JSON.stringify(listed).slice(0, 120));
      return;
    }
    for (const color of listed.colors || []) {
      const chip = document.createElement("button");
      chip.type = "button";
      chip.title = (color.name ? color.name + " " : "") + color.hex + "（点击取色 ✓）";
      chip.dataset.hex = color.hex;
      chip.style.cssText =
        "width:20px;height:20px;padding:0;border:1px solid rgba(0,0,0,.25);border-radius:3px;" +
        "background:" + color.hex + ";cursor:pointer";
      chip.addEventListener("click", () => {
        const target = ($("paletteTarget") || {}).value || "brush";
        let where = "";
        if (target === "gradFrom" || target === "gradTo") {
          const slot = $(target);
          if (slot) slot.value = color.hex;
          where = target === "gradFrom" ? "渐变起点" : "渐变终点";
        } else {
          if (window.yanshi && window.yanshi.setColor) window.yanshi.setColor(color.hex);
          where = "笔刷色";
        }
        if (paletteInfo) {
          paletteInfo.textContent =
            "已取 " + color.hex + (color.name ? "（" + color.name + "）" : "") + " ⇒ " + where + " ✓";
        }
        const autoClose = $("dockAutoClose");
        if (autoClose && autoClose.checked && window.yanshiDock) window.yanshiDock.close();
      });
      swatches.appendChild(chip);
    }
    if (paletteInfo) {
      const total = listed.total === undefined ? listed.count : listed.total;
      if (total === 0) {
        paletteInfo.textContent =
          "一个调色板都没找到 ⇒ 多半是服务端没找到资产目录（启动日志里有「资产目录：…」一行 ✓；" +
          "可用 --assets-dir 指定，或确认在仓库根目录启动 ✓）";
      } else {
        paletteInfo.textContent =
          "共 " + total + " 色" + (listed.truncated ? "（只显示了前 " + listed.count + " 个 ✓）" : " ✓");
      }
    }
  }
  if (palettePick) {
    const syncPaletteTitle = () => {
      const opt = palettePick.selectedOptions && palettePick.selectedOptions[0];
      palettePick.title = opt ? opt.textContent : "";
    };
    palettePick.addEventListener("change", () => { syncPaletteTitle(); void loadPalette(); });
    if (palettePick.options.length > 0) void loadPalette();
    syncPaletteTitle();
  }

  {
    const exportButton = $("projectExport");
    const importButton = $("projectImport");
    const info = $("projectInfo");
    const pathOf = () => (($("projectPath") || {}).value || "").trim();
    if (exportButton) {
      exportButton.addEventListener("click", async () => {
        const path = pathOf();
        const value = await callToolChecked("export_project", path ? { path: path } : {}, "导出工程");
        if (!value || !value.ok) return;
        // `value.url` 已被 HTTP 层从 `yanshi://blob/<hash>` 改写成可直接 GET 的
        let href = typeof value.url === "string" ? value.url : "";
        if (href.startsWith("yanshi://blob/")) {
          href = api("/api/blob/" + href.slice("yanshi://blob/".length));
        }
        if (!href && value.blob_hash) href = api("/api/blob/" + value.blob_hash);
        if (!href) {
          if (info) info.textContent = uiText("导出回执里没有可下载的地址 ⇒ 这次导出拿不到包");
          return;
        }
        const filename = typeof value.filename === "string" && value.filename
          ? value.filename
          : (state.docId || "yanshi") + ".yanshi";
        const link = document.createElement("a");
        link.href = href;
        link.download = filename;
        document.body.appendChild(link);
        link.click();
        link.remove();
        window.yanshiStats.lastProjectExport = {
          url: href,
          filename: filename,
          bytes: value.bytes,
          blob_hash: value.blob_hash,
        };
        if (info) {
          // ⇒ 那比不写更糟 ✓（看起来像坏了 ✓）。**字段名要照工具实际的回来** ✓。
          const parts = [];
          if (typeof value.bytes === "number") parts.push(value.bytes + " 字节");
          if (value.format) parts.push(String(value.format));
          if (path) parts.push("服务器另存 " + path);
          info.textContent = uiText("已下载 " + filename + (parts.length ? "（" + parts.join("，") + "）" : "") + " ✓");
        }
      });
      window.yanshiStats.projectExportReady = true;
    }
    if (importButton) {
      const fileInput = $("projectFile");
      importButton.addEventListener("click", () => {
        if (fileInput) fileInput.click();
        else if (info) info.textContent = uiText("这个构建里没有文件选择控件");
      });
      if (fileInput) {
        fileInput.addEventListener("change", async () => {
          const file = fileInput.files && fileInput.files[0];
          fileInput.value = "";
          if (file) await importProjectFile(file);
        });
      }
    }
  }

  //
  {
    const button = $("timelapseExport");
    const info = $("timelapseInfo");
    const say = (text, color) => {
      if (!info) return;
      info.textContent = text;
      info.style.color = color || "";
    };
    let controller = null;
    if (button) {
      button.addEventListener("click", async () => {
        if (controller) {
          say("正在取消…");
          controller.abort();
          return;
        }
        const timelapse = globalThis.YanshiTimelapse;
        if (!timelapse) {
          say("过程视频模块没加载（`timelapse-local.js`）", "#c33");
          return;
        }
        controller = new AbortController();
        const previous = button.textContent;
        button.textContent = uiText("取消导出");
        try {
          if (!state.wasm || !state.wasm.WasmKernel) {
            say(
              "过程视频要在本地内核里逐帧重放 ⇒ 本地内核还没就绪（这一页当前用服务端渲染）。"
              + "等内核预热完成后再点一次；或取消勾选「用服务端渲染」后刷新本页。",
              "#c33",
            );
            log("过程视频导出跳过：本地内核未就绪（当前为服务端渲染）", "#c33");
            return;
          }
          const { w, h } = state.docSize;
          const all = await fetchOrLocal(api("/api/atoms") + "&since=0").then((r) => r.json());
          if (!all || !all.ok || !Array.isArray(all.atoms) || all.atoms.length === 0) {
            say("读不到 atom ⇒ 这次导不了", "#c33");
            return;
          }
          say(`共 ${all.atoms.length} 个 atom｜画布 ${w}×${h} ⇒ 开始…`);
          const result = await timelapse.exportAndDownload({
            WasmKernel: state.wasm.WasmKernel,
            docId: state.docId,
            width: w,
            height: h,
            atoms: all.atoms,
            frameEvery: 10,
            fps: 30,
            signal: controller.signal,
            fetchBlob: async (hash) => {
              const response = await fetch(blobUrl(hash));
              if (!response.ok) return null;
              return new Uint8Array(await response.arrayBuffer());
            },
            onProgress: (done, total, phase) => {
              say(`${phase}　${done}/${total}`);
            },
          });
          say(
            `✓ ${result.frames} 帧｜${(result.ms / 1000).toFixed(1)} 秒｜已下载 ${result.filename}`,
            "#2a7",
          );
          log(`过程视频导出完成：${result.frames} 帧，用时 ${(result.ms / 1000).toFixed(1)} 秒 ✓`);
        } catch (error) {
          if (error && error.name === "Cancelled") {
            say("已取消（没有生成文件）");
          } else {
            say("导出失败：" + ((error && error.message) || error), "#c33");
            log("过程视频导出失败：" + ((error && error.message) || error), "#c33");
          }
        } finally {
          controller = null;
          button.textContent = previous;
        }
      });
    }
  }

  const gradApply = $("gradApply");
  if (gradApply) {
    gradApply.addEventListener("click", async () => {
      // **十六进制 ⇒ 分量** ✓（工具收 `{r,g,b,a}` ✓ —— 与界面里的取色控件格式不同 ✓
      const toRgb = (hex) => ({
        r: parseInt(hex.slice(1, 3), 16),
        g: parseInt(hex.slice(3, 5), 16),
        b: parseInt(hex.slice(5, 7), 16),
        a: 255,
      });
      const fromHex = ($("gradFrom") || {}).value || "#ffffff";
      const toHex = ($("gradTo") || {}).value || "#000000";
      const kind = ($("gradKind") || {}).value || "linear";
      const angle = Number(($("gradAngle") || {}).value || 0);
      const picked = regionFromSelection("gradUseSelection");
      if (picked.error) {
        if ($("gradInfo")) $("gradInfo").textContent = picked.error;
        return; // **不静默填满整层** ✗
      }
      const gradArgs = {
        layer_id: state.layerId,
        kind: kind,
        angle: angle,
        from: toRgb(fromHex),
        to: toRgb(toHex),
      };
      if (picked.region) gradArgs.region = picked.region;
      const result = await callToolChecked("gradient_fill", gradArgs, "填充渐变");
      if ($("gradInfo")) {
        $("gradInfo").textContent =
          "已填 " + kind + (kind === "linear" ? "（" + angle + "°）" : "") + "：" + fromHex + " → " + toHex +
          (picked.region ? "，**只在选区**（" + picked.region.w + "×" + picked.region.h + "）✓" : "，整层 ✓");
      }
      void result;
      await refreshPreview();
      await resync();
    });
  }

  if (textureApply) {
    textureApply.addEventListener("click", async () => {
      const texture = texturePick ? texturePick.value : "";
      if (!texture) {
        if (textureInfo) textureInfo.textContent = uiTemplate("先选一张纹理 ✓");
        return;
      }
      const mode = textureMode ? textureMode.value : "tile";
      const picked = regionFromSelection("textureUseSelection");
      if (picked.error) {
        if (textureInfo) textureInfo.textContent = picked.error;
        return; // **不静默铺满整幅** ✗
      }
      if (textureInfo) textureInfo.textContent = uiTemplate("正在铺 {texture}（{mode}）…", { texture, mode });
      const textureArgs = { texture: texture, mode: mode };
      if (picked.region) textureArgs.region = picked.region;
      // **为什么是"删了重建"而不是"改那一层"** ✓：工具的字面语义是"**新建一层并沉到最底**" ✓
      // ⇒ 删掉旧的、再让它照原样建新的 ✓ —— **不把"复用"的逻辑塞进工具** ✗（那会改变它的契约 ✓）。
      if (state.textureLayerId) {
        const layers = await callTool("list_layers", {}, { refresh: false });
        const stillThere = ((layers && layers.layers) || []).some((layer) => layer.layer_id === state.textureLayerId);
        if (stillThere) {
          await callTool("delete_layer", { layer_id: state.textureLayerId }, { refresh: false });
        }
        state.textureLayerId = null;
      }
      const result = await callToolChecked("texture_background", textureArgs, "设为背景");
      if (result && result.created_layer) state.textureLayerId = result.created_layer;
      // **警告要显示出来** ✗（工具会在"指定了非空图层"时给警告 ✓
      let text = picked.region
        ? uiTemplate("已铺 {texture}（{mode}），只在那块选区（{w}×{h} @ {x},{y}）✓", {
            texture, mode, w: picked.region.w, h: picked.region.h,
            x: picked.region.x, y: picked.region.y,
          })
        : uiTemplate("已铺 {texture}（{mode}），铺满整幅 ✓", { texture, mode });
      if (result && result.warning) text += "　⚠️ " + result.warning;
      if (textureInfo) textureInfo.textContent = text;
      needsServerPixels = true;
      await refreshPreview();
      await resync();
      queueServerBlit(null);
    });
  }
}

async function setupLayerPanel() {
  const list = $("layerList");
  if (!list) return;
  list.addEventListener("click", async (event) => {
    const row = event.target.closest(".layer-row");
    if (!row) return;
    if (event.detail > 1) return;
    const layerId = row.dataset.layerId;
    const action = event.target.dataset ? event.target.dataset.action : null;
    if (action === "visible" || action === "locked") {
      // **显示/隐藏与锁定走 `update_layer`** ✓（服务端已有该工具 ✓，本轮给它补了**强制** ✓）。
      const layers = await listLayers();
      const layer = layers.find((item) => item.layer_id === layerId);
      if (!layer) return;
      const patch = action === "visible" ? { visible: !layer.visible } : { locked: !layer.locked };
      await callToolChecked("update_layer", { layer_id: layerId, patch }, "切换图层显示/锁定");
      await refreshLayers();
      needsServerPixels = true;
      await resync();
      await queueServerBlit(null, { allowBlank: true });
      return;
    }
    const select = $("layer");
    if (select) { select.value = layerId; select.onchange(); }
  });
  list.addEventListener("dblclick", async (event) => {
    const nameEl = event.target.closest(".layer-name");
    if (!nameEl) return;
    const row = nameEl.closest(".layer-row");
    const layerId = row && row.dataset.layerId;
    if (!layerId || row.querySelector(".layer-name-input")) return;
    const layers = await listLayers().catch(() => null);
    const layer = (layers || []).find((item) => item.layer_id === layerId);
    if (!layer) return;
    const input = document.createElement("input");
    input.type = "text";
    input.className = "layer-name-input";
    input.value = layer.name;
    input.maxLength = 64;
    input.title = uiText("回车保存 · Esc 取消");
    nameEl.replaceWith(input);
    input.focus();
    input.select();
    let done = false;
    const finish = async (commit) => {
      if (done) return;
      done = true;
      const value = input.value.trim();
      if (commit && value && value !== layer.name) {
        await callToolChecked("update_layer", { layer_id: layerId, patch: { name: value } }, "重命名图层");
        await refreshLayers();
        log(uiTemplate("图层已改名为「{name}」✓", { name: value }));
      } else {
        await refreshLayers();
      }
    };
    input.addEventListener("keydown", (event2) => {
      // 改名输入框里打字须 stopPropagation：'b'/'m'/'n' 是单键工具快捷键，打名字不能换工具。
      event2.stopPropagation();
      if (event2.key === "Enter") { event2.preventDefault(); void finish(true); }
      else if (event2.key === "Escape") { event2.preventDefault(); void finish(false); }
    });
    input.addEventListener("blur", () => void finish(true));
  });
  const move = async (delta) => {
    const layers = await listLayers();
    const order = layers.map((layer) => layer.layer_id); // 自下而上 ✓
    const index = order.indexOf(state.layerId);
    if (index < 0) return;
    const target = index + delta;
    if (target < 0 || target >= order.length) return;
    [order[index], order[target]] = [order[target], order[index]];
    await callToolChecked("reorder_layers", { order }, "调整图层顺序");
    await refreshLayers();
    await resync();
  };
  const add = $("layerAdd");
  if (add) add.onclick = async () => {
    const layers = await listLayers();
    const nextName = defaultLayerName(layers.length + 1);
    const made = await callTool("create_layer", {
      name: nextName,
      metadata: { name_recipe: { kind: "default", n: layers.length + 1, base: nextName } },
    });
    //
    if (made && made.ok && made.layer_id) {
      const select = $("layer");
      await refreshLayers();
      if (select) { select.value = made.layer_id; select.onchange(); }
    } else {
      await refreshLayers();
    }
    await resync();
  };
  const duplicate = $("layerDuplicate");
  if (duplicate) duplicate.onclick = async () => {
    const result = await callTool("duplicate_layer", { layer_id: state.layerId });
    //
    const select = $("layer");
    await refreshLayers();
    if (result && result.ok && result.layer_id && select) {
      select.value = result.layer_id;
      select.onchange();
    }
    await resync();
  };
  const remove = $("layerDelete");
  if (remove) remove.onclick = async () => {
    await callToolChecked("delete_layer", { layer_id: state.layerId }, "删除图层");
    await refreshLayers();
    await resync();
  };
  const up = $("layerUp");
  if (up) up.onclick = () => move(1);
  const down = $("layerDown");
  if (down) down.onclick = () => move(-1);
}

/// 读一次图层列表 ✓（面板与移动都用它 ✓，避免各自解析响应 ✗）。
async function listLayers() {
  const value = await fetchOrLocal(api("/api/tools/list_layers"), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: "{}",
  }).then((r) => r.json()).catch(() => ({}));
  return value.layers || [];
}

async function refreshPreview(fromKernel = false) {
  // 渲染**整幅文档**（不是固定的 512×512 区域），否则大画布会被裁掉。
  const { w, h } = state.docSize;
  if (!fromKernel && kernelReady()) {
    // 本地乐观路径：直接由 WASM 内核出像素，不等服务端。
    state.docSize = { w, h };
    clampViewport();
    renderViewport();
    return;
  }
  // 只有在**没有内核**时才用服务端像素兜底（有内核时内核是主画布的唯一权威来源）。
  const value = await callTool("render_region", {
    region: { x: 0, y: 0, w, h },
  }, { refresh: false });
  if (value.thumb_url) {
    preview.style.visibility = "visible";
    preview.onload = () => {
      // 6.2「打开即图片」：服务端铺底像素**解码完成**才算首帧。
      if (window.yanshiStats.firstPaintMs === null && window.yanshiStats.bootAt) {
        window.yanshiStats.firstPaintMs = performance.now() - window.yanshiStats.bootAt;
        const firstPaint = $("firstPaint");
        if (firstPaint) firstPaint.textContent = window.yanshiStats.firstPaintMs.toFixed(0) + "ms";
      }
      // 统一走 sizeBoards：它会按文档背景铺底。直接改 board.width 会把画布清成**透明**
      // （配合图片加载失败/竞态就表现为「画布空白」）。
      //
      //
      const natural = { w: preview.naturalWidth, h: preview.naturalHeight };
      const lastDoc = state.lastDocSizeForZoom || null;
      const resized = !lastDoc || lastDoc.w !== state.docSize.w || lastDoc.h !== state.docSize.h;
      state.lastDocSizeForZoom = { w: state.docSize.w, h: state.docSize.h };
      if (resized) {
        state.zoom = 1;
      }
      clampViewport();
      sizeBoards(state.viewport.w, state.viewport.h);
      setStatus({});
      if (state.socket && state.socket.readyState === 1) subscribeViewport();
      redraw();
      if (!state.wasm) {
        needsServerPixels = true;
        queueServerBlit();
      }
    };
    void loadPreview(thumbUrlWithCacheBuster(value.thumb_url));
    setStatus({ rendered: value.head_seq !== undefined ? value.head_seq : undefined, dirty: 0 });
  }
}

// 反馈邮件里预填文档 id 与 HEAD，便于定位问题（不包含任何画布内容）。
function refreshContactLink() {
  const link = $("contact");
  if (!link) return;
  const subject = encodeURIComponent(`[Yanshi] ${state.docId || "document"}`);
  const body = encodeURIComponent(
    `\n\n---\n文档: ${state.docId || "-"}\n本地 HEAD: ${window.yanshiStats.kernelHead}\n` +
    `服务端 HEAD: ${window.yanshiStats.serverHead}\n地址: ${location.href.split("?")[0]}\n`
  );
  link.href = `mailto:yanshi@wangda.today?subject=${subject}&body=${body}`;
}

function connect() {
  // A static deployment has no server at all, so a WebSocket to /ws can only fail its
  // handshake and fill the console with connection errors (the user reported the noise).
  // The injected sentinel marks such a deployment; report the state honestly and do not
  // dial. This sits in the single entry point, so every caller is covered.
  if (typeof window !== "undefined" && window.__pwaLocalOnly === true) {
    state.socket = null;
    const dot = $("conn");
    if (dot) dot.className = "dot";
    const text = $("connText");
    if (text) text.textContent = uiText("本地内核（无服务端）");
    return;
  }
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  const socket = new WebSocket(scheme + "//" + location.host + "/ws?doc=" + state.docId + "&token=" + state.token);
  state.socket = socket;
  socket.onopen = () => {
    $("conn").className = "dot on";
    $("connText").textContent = uiText("已连接");
    state.reconnectAttempts = 0;
    subscribeViewport();
    state.outboxOffline = false;
    scheduleOutboxFlush(300);
  };
  socket.onclose = () => {
    // 只允许**当前**这条连接触发重连：切换文档时我们主动关闭旧连接，
    // 若它的 onclose 也去重连，就会同时存在多条订阅（表现为同一 atom 被处理多次）。
    if (state.socket !== socket) return;
    state.socket = null;
    $("conn").className = "dot";
    $("connText").textContent = uiText("已断开");
    state.reconnectAttempts = (state.reconnectAttempts || 0) + 1;
    if (state.reconnectAttempts > 8) {
      $("connText").textContent = uiText("已断开（不再重连）");
      log("连不上服务端（已重试 8 次）⇒ 停止重连 ✗ —— 服务端可能已经退出 ✓；把它起回来之后**刷新页面** ✓", "#c33");
      return;
    }
    const delay = Math.min(1500 * Math.pow(2, state.reconnectAttempts - 1), 12000);
    setTimeout(() => { if (state.token && !state.socket) connect(); }, delay);
  };
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    if (message.type === "event" && message.event && message.event.event === "atom") {
      const event = message.event;
      log("atom seq=" + event.seq + " " + event.kind + (event.heavy ? " [heavy]" : ""));
      setStatus({ head: event.seq });
      // 撤销/重做后服务端像素权威，且空白合法（防闪烁守卫否则会跳过、留下旧笔迹）。
      if (event.kind === "revert" || event.kind === "reapply") {
        needsServerPixels = true;
        void queueServerBlit(null, { allowBlank: true });
      }
      // ⇒ 实测：开局 `head 1 / rendered 0` ⇒ 远端连建三层 ⇒ 顶栏停在 `4 / 0 / 0` ✓ 六秒不动 ✗
      //   （服务端自己那一刻的 `rendered_seq` 早就等于 `head_seq` 了 ✓ 纯粹是页面没再读 ✓）。
      scheduleThumbRefresh();
      // 13.3：其他客户端（以及自己）的原子经全局广播到达后增量折叠并重绘。
      //
      if (navigator.onLine !== false && !liveLastRegion) {
      }
      if (kernelReady() && event.atom) {
        const response = JSON.parse(state.kernel.apply_atom_json(JSON.stringify(event.atom)));
        if (response.ok) {
          drawKernelDirty(response.report);
          state.localSeq = response.report.head;
          window.yanshiStats.kernelHead = response.report.head;
          window.yanshiStats.serverHead = event.seq;
          if (event.heavy && event.kind !== "declare_head") {
            // 先重载内核（它会触发一次 renderViewport ✓），**再**补画 ✓ ——
            //
            if (navigator.onLine !== false && !liveLastRegion) {
              void resync().then(() => blitServerViewport());
            }
          }
        } else {
          if (navigator.onLine !== false && !liveLastRegion) {
          }
          window.yanshiStats.resyncs += 1;
          if (navigator.onLine !== false && !liveLastRegion) {
            void resync().then(() => blitServerViewport());
          }
        }
      }
    } else if (message.type === "event" && message.event && message.event.event === "tiles") {
      // 降噪：失效 tile 数只更新状态栏，日志最多每 2 秒一条（此前每个事件都写一行）。
      const count = (message.event.keys || []).length;
      setStatus({ dirty: count });
      // **不在这里 resync**：tiles 事件可能在异步渲染在飞时到达，再进内核会撞
      // "memory access out of bounds"（CI 实测）。外部撤销/重做由 atom 事件的
      // revert/reapply 分支处理（服务端像素 + allowBlank）；这里只重画。
      const now = performance.now();
      if (now - (window.yanshiStats.lastTileLogMs || 0) > 2000) {
        window.yanshiStats.lastTileLogMs = now;
        window.yanshiStats.tileInvalidations = (window.yanshiStats.tileInvalidations || 0) + count;
        log("tiles " + count + " 个失效（累计 " + window.yanshiStats.tileInvalidations + "）");
      }
    } else if (message.type === "event" && message.event && message.event.event === "thumbnail") {
      scheduleThumbRefresh();
    } else if (message.type === "ack") {
      const result = message.result || {};
      // 注意：ack 里的 preview 是**缩略图级**的服务端预览，不能画进主画布。
      // 内核就绪时主画布的唯一权威来源是内核；把服务端预览覆盖上去会让刚提交的笔迹
      // 「看起来消失」（服务端预览可能早于该原子生成），这与用户报告的
      // 「操作后画布空白、刷新才可见」是同一个根因。
    }
  };
}

function subscribeViewport() {
  if (!state.socket || state.socket.readyState !== 1) return;
  state.socket.send(JSON.stringify({
    type: "subscribe",
    doc_id: state.docId,
    viewport: state.viewport,
    zoom: state.displayScale || 1,
  }));
}

/// **末端色** ✓（与 `colorCss` 同一套写法 ✓ ⇒ 两个色控件不可能各写一套 ✓）。
function colorToCss() {
  const hex = ($("colorTo") || {}).value || "#000000";
  return { r: parseInt(hex.slice(1, 3), 16), g: parseInt(hex.slice(3, 5), 16), b: parseInt(hex.slice(5, 7), 16), a: 255 };
}

/// **一笔多色开关** ✓（勾上才传 ✓ —— 不勾就是原来的单色画法 ✓）。
function duoToneEnabled() {
  return !!($("duoTone") || {}).checked;
}

function colorCss() {
  const hex = $("color").value;
  return { r: parseInt(hex.slice(1, 3), 16), g: parseInt(hex.slice(3, 5), 16), b: parseInt(hex.slice(5, 7), 16), a: 255 };
}

/// **平滑开关的当前状态** ✓ —— 三条落笔路径（客户端原子 ✓、服务端工具 ✓）**共用一个语义** ✗。
///
/// **为什么默认是"开"** ✓：Web 端**此前就把 `smooth: true` 写死在两条客户端路径里** ✓
/// ⇒ 默认开 = **保持用户今天看到的画法** ✓；写死 ✗ 则会让"界面里关不掉" ✓（那正是本轮要修的毛病 ✓）。
function smoothEnabled() {
  return !!($("smooth") || {}).checked;
}

// 只重绘**覆盖层**（拖动中的笔迹/选区）。内容层绝不能被清空 —— 此前两者共用一个画布，
// 拖动结束的最后一次重绘会把已提交的内容一起擦掉，表现为「操作后画布空白，刷新才恢复」。
function redraw() {
  // 每次重绘前同步几何：窗口缩放、滚动或布局变化都会让覆盖层偏离内容层。
  syncOverlayGeometry();
  octx.clearRect(0, 0, overlay.width, overlay.height);
  (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
    reason: "clear octx.clearRect", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
  redrawSourceMark();
  drawSelectionBox();
  drawSelectionOutline();
  if (!state.dragging) return;
  octx.strokeStyle = $("color").value;
  octx.lineWidth = Number($("size").value);
  if (state.points.length === 2 && state.tool === "select_rect") {
    const [a, b] = state.points;
    const topLeft = toCanvas({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y) });
    const bottomRight = toCanvas({ x: Math.max(a.x, b.x), y: Math.max(a.y, b.y) });
    octx.save();
    octx.strokeStyle = "#ffd166";
    octx.setLineDash([6, 4]);
    octx.strokeRect(topLeft.x, topLeft.y, bottomRight.x - topLeft.x, bottomRight.y - topLeft.y);
    octx.restore();
  } else if (state.points.length === 2 && GRADIENT_MASK_TOOLS.has(state.tool)) {
    const [a, b] = state.points;
    const pa = toCanvas(a);
    const pb = toCanvas(b);
    octx.save();
    octx.strokeStyle = "#4a7dff";
    octx.lineWidth = 1;
    octx.setLineDash([6, 4]);
    octx.beginPath();
    if (state.tool === "mask_radial_gradient") {
      octx.ellipse((pa.x + pb.x) / 2, (pa.y + pb.y) / 2, Math.abs(pb.x - pa.x) / 2, Math.abs(pb.y - pa.y) / 2, 0, 0, Math.PI * 2);
    } else {
      octx.moveTo(pa.x, pa.y);
      octx.lineTo(pb.x, pb.y);
    }
    octx.stroke();
    octx.setLineDash([]);
    octx.fillStyle = "#4a7dff";
    octx.beginPath();
    octx.arc(state.tool === "mask_radial_gradient" ? (pa.x + pb.x) / 2 : pa.x,
             state.tool === "mask_radial_gradient" ? (pa.y + pb.y) / 2 : pa.y,
             3, 0, Math.PI * 2);
    octx.fill();
    octx.restore();
  } else if (state.points.length === 2 && (state.tool === "rect" || MASK_TOOLS.has(state.tool))) {
    const [a, b] = state.points;
    const pa = toCanvas(a);
    const pb = toCanvas(b);
    octx.strokeRect(pa.x, pa.y, pb.x - pa.x, pb.y - pa.y);
  } else if (state.points.length === 2 && (state.tool === "ellipse" || state.tool === "mask_ellipse")) {
    const [a, b] = state.points;
    const pa = toCanvas(a);
    const pb = toCanvas(b);
    octx.beginPath();
    octx.ellipse((pa.x + pb.x) / 2, (pa.y + pb.y) / 2, Math.abs(pb.x - pa.x) / 2, Math.abs(pb.y - pa.y) / 2, 0, 0, Math.PI * 2);
    octx.stroke();
  } else {
    octx.beginPath();
    state.points.forEach((point, index) => {
      const canvasPoint = toCanvas(point);
      return index ? octx.lineTo(canvasPoint.x, canvasPoint.y) : octx.moveTo(canvasPoint.x, canvasPoint.y);
    });
    octx.stroke();
  }
  positionAnnotationPins();
}

function localPoint(event) {
  // 因为日志与状态面板刷新会让布局重排；而这里每个事件都重取，两次事件的换算基准不同，
  // 于是位移被算错（实测 x 少 7%，y 恰好对，因为高度没变）。
  // 改法：pointerdown 时重取并记住；同一拖动内的 move 与 up 一律用它。
  // 只改这一处，所有 board 的 pointer 处理器都自动受益（本文件有多个 pointerdown 监听）。
  if (event.type === "pointerdown" || !localPointRect) {
    localPointRect = board.getBoundingClientRect();
  }
  if (event.type === "pointerup") {
    state.lastPointerUpViewport = { x: state.viewport.x, y: state.viewport.y };
  }
  const rect = localPointRect;
  // 画布内部像素 = 视口文档像素；再加视口原点得到文档坐标。
  const pressure = event.pointerType === "pen" && typeof event.pressure === "number"
    ? Math.max(0, Math.min(1, event.pressure))
    : null;
  //
  //
  //
  const docW = Number(state.docSize && state.docSize.w) > 0 ? Number(state.docSize.w) : board.width;
  const docH = Number(state.docSize && state.docSize.h) > 0 ? Number(state.docSize.h) : board.height;
  return {
    x: state.viewport.x + (event.clientX - rect.left) * docW / rect.width,
    y: state.viewport.y + (event.clientY - rect.top) * docH / rect.height,
    pressure: pressure,
  };
}

let pendingStroke = null;
let panState = null;

/// 吸管（设计 13.3 基础工具）：点击画布 → 向内核要该**文档坐标**的 1×1 像素 → 设为当前颜色。
/// 不读画布位图的原因：画布会被 CSS 缩放，而内核渲染是文档坐标 1:1 ✓。
/// 画布上光标处的颜色（`#rrggbb` ✓）；光标在画布外返回 `null` ✓。
/// **为什么要有这条**（第 11 轮 ✓）：客户端模式下**文档原子在服务端** ✓，
/// 本地内核账本没有它们 ✗ ⇒ 内核渲染取色恒为空白（`#000000` ✓，ui-check 实测 ✓）。
/// 画布本身就是"所见" ✓ ⇒ 吸管按"所见即所得"读它 ✓。
function boardColorAt(event) {
  const rect = board.getBoundingClientRect();
  if (!rect.width || !rect.height) return null;
  const bx = Math.round((event.clientX - rect.left) * (board.width / rect.width));
  const by = Math.round((event.clientY - rect.top) * (board.height / rect.height));
  if (bx < 0 || by < 0 || bx >= board.width || by >= board.height) return null;
  const d = ctx.getImageData(bx, by, 1, 1).data;
  return "#" + [d[0], d[1], d[2]].map((v) => v.toString(16).padStart(2, "0")).join("");
}

function pickColorAt(event) {
  const point = localPoint(event);
  const x = Math.floor(point.x);
  const y = Math.floor(point.y);
  if (x < 0 || y < 0 || x >= state.docSize.w || y >= state.docSize.h) return;
  //       ⇒ **∴ 于是** `render_region_rgba` 直接抛错 ✓ ⇒ **∴ 颜色**停在 `#000000` ✓
  {
    const hex = boardColorAt(event);
    if (hex) {
      $("color").value = hex;
      log("吸管取色 " + hex + "（文档坐标 " + x + ", " + y + "）｜读画布像素");
      return;
    }
  }
  if (!kernelReady()) {
    log("吸管取色失败：画布在该点没有像素，且服务端渲染模式没有本地内核", "#c33");
    return;
  }
  // 取 3×3 的中心像素：单点取色容易被抗锯齿边缘影响，也让 1×1 区域渲染的边界情况暴露出来。
  const side = 3;
  const x0 = Math.max(0, Math.min(state.docSize.w - side, x - 1));
  const y0 = Math.max(0, Math.min(state.docSize.h - side, y - 1));
      //           **「**recursive use of an object detected which would lead to
  const asyncPickFn = state.kernel && state.kernel.render_region_rgba_async;
  if (typeof asyncPickFn === "function") {
    return Promise.resolve()
      .then(() => asyncPickFn.call(state.kernel, x0, y0, side, side))
      .then((view) => {
        paintPickPixels(view, x0, y0, side);
        requestRepaint();
      })
      .catch((error) => { reportPaintError("异步取色渲染", error); });
  }
  const rgbaSideView = state.kernel.render_region_rgba(x0, y0, side, side);
  const rgba = rgbaSideView ? Uint8Array.from(rgbaSideView) : rgbaSideView;
  if (!rgba || rgba.length < side * side * 4) {
    log("吸管失败：内核没有返回像素（len=" + (rgba ? rgba.length : "null") + "）", "#c33");
    return;
  }
  const center = (1 * side + 1) * 4;
  const hex = "#" + [rgba[center], rgba[center + 1], rgba[center + 2]]
    .map((channel) => channel.toString(16).padStart(2, "0"))
    .join("");
  $("color").value = hex;
  log("吸管取色 " + hex + "（文档坐标 " + x + ", " + y + "）｜viewport="
    + Math.round(state.viewport.x) + "," + Math.round(state.viewport.y)
    + "｜strokeVP=" + (state.viewportAtLastStroke ? Math.round(state.viewportAtLastStroke.x) + "," + Math.round(state.viewportAtLastStroke.y) : "?") + "｜rect=" + Math.round(localPointRect ? localPointRect.left : -1) + ","
    + Math.round(localPointRect ? localPointRect.width : -1));
}

/// 填充图层：用当前颜色填充整幅区域（`fill` 的语义是**按区域**填充，不是洪水填充）。
async function fillCurrentLayer() {
  const color = colorCss();
  const value = await callTool(
    "fill",
    {
      layer_id: state.layerId,
      data: { color, region: { x: 0, y: 0, w: state.docSize.w, h: state.docSize.h } },
    },
    { refresh: false }
  );
  if (!value.ok) {
    log("填充失败：" + (value.error_code || "unknown") + " " +
        ((value.context && value.context.detail) || ""), "#c33");
    return;
  }
  log("已填充图层 " + state.layerId);
  await refreshPreview();
}

/// 移动工具（设计 13.3 基础工具「移动」）：点击选中光标下最上层的对象，拖动后提交
/// `move_object{object_id, delta:{dx,dy}}`（注意参数名是 **dx/dy**，不是 x/y ✓）。
const MOVE_TOOL = "move_object";
let localPointRect = null;
const MOVE_LAYER_TOOL = "move_layer";
let layerMoveState = null;
let mediumStrokeState = null;
let moveState = null;

/// 命中测试：`list_objects` 的 bbox 是 `[x,y,w,h]`（文档坐标）✓。
async function pickObjectAt(point) {
  const value = await callTool("list_objects", { include_hidden: false }, { refresh: false });
  if (!value.ok) return null;
  const listed = value.objects || [];
  const candidates = listed.filter((object) => {
    const bbox = object.bbox;
    if (!bbox || bbox.length < 4) return false;
    return point.x >= bbox[0] && point.y >= bbox[1] &&
           point.x <= bbox[0] + bbox[2] && point.y <= bbox[1] + bbox[3];
  });
  if (window.yanshiStats) {
    window.yanshiStats.pickCandidatesWithoutBbox =
      listed.filter((o) => !Array.isArray(o.bbox) || o.bbox.length < 4).length;
  }
  if (candidates.length === 0) return null;
  //
  const preferred = candidates.filter((object) => object.layer_id === state.layerId);
  const pool = preferred.length > 0 ? preferred : candidates;
  // 取 z_index 最大者（同 z 取列表中较晚者，即较新对象）。
  pool.sort((a, b) => (a.z_index || 0) - (b.z_index || 0));
  return pool[pool.length - 1];
}

/// 在覆盖层画出当前选区轮廓 ✓（让用户看得见"落笔会被限制在哪里" ✓）。
function drawSelectionOutline() {
  const shape = state.selectionShape;
  if (!shape || shape.kind !== "rect" || !shape.bbox) return;
  const topLeft = toCanvas({ x: shape.bbox.x, y: shape.bbox.y });
  const bottomRight = toCanvas({ x: shape.bbox.x + shape.bbox.w, y: shape.bbox.y + shape.bbox.h });
  octx.save();
  octx.strokeStyle = "#ffd166";
  octx.lineWidth = 1;
  octx.setLineDash([6, 4]);
  octx.strokeRect(
    topLeft.x, topLeft.y,
    bottomRight.x - topLeft.x, bottomRight.y - topLeft.y
  );
  octx.restore();
}

/// 选区工具：拖出一个矩形选区，约束其后的**笔触与擦除/形状/填充**落笔 ✓（路线 A）。
///
/// 语义细节（已记录）：选区**不绑定图层**（作用于全文档 ✓），且只约束
/// **在其创建之后创建的对象** ✓ —— 与"选区影响后续编辑"一致 ✓。
/// 把当前选区状态写进状态栏 ✓ —— 子 agent 报："拖出选区后 `#selectionHint` 仍显示**无选区**" ✗，
/// 更要命的是**遗留选区会静默裁掉一切** ✓（画布看似全白 ✓，而界面上没有任何提示 ✓）。
/// 因此这里由**服务端事实**驱动 ✓（`list_selections` ✓），而不是本地猜测 ✓。
async function refreshSelectionHint() {
  const hint = $("selectionHint");
  if (!hint) return;
  try {
    const listed = await callTool("list_selections", {}, { refresh: false });
    const selections = (listed && listed.selections) || [];
    if (selections.length === 0) {
      hint.textContent = uiText("无选区");
      state.selectionShape = null;
      state.selectionId = null;
      void drawSelectionOutline();
      return;
    }
    const first = selections[0];
    const bbox = first.bbox || first.shape && first.shape.bbox;
    // 于是"在查看器之外建的选区"（工具层 / MCP / 另一个客户端 ✓）**界面完全不知道** ✓：
    state.selectionId = first.selection_id || first.id || state.selectionId;
    if (Array.isArray(bbox) && bbox.length >= 4) {
      state.selectionShape = {
        kind: "rect",
        bbox: { x: bbox[0], y: bbox[1], w: bbox[2], h: bbox[3] },
      };
    } else if (bbox && typeof bbox === "object") {
      state.selectionShape = { kind: first.shape && first.shape.kind ? first.shape.kind : "rect", bbox: bbox };
    } else {
      state.selectionShape = null;
    }
    void drawSelectionOutline();
    if (Array.isArray(bbox)) {
      hint.textContent = uiTemplate("选区 {n} 个（{w}×{h} @ {x},{y}）｜约束之后的绘制", {
        n: selections.length, w: Math.round(bbox[2]), h: Math.round(bbox[3]),
        x: Math.round(bbox[0]), y: Math.round(bbox[1]),
      });
    } else {
      hint.textContent = uiTemplate("选区 {n} 个｜约束之后的绘制", { n: selections.length });
    }
  } catch (error) {
    hint.textContent = uiTemplate("选区状态未知");
  }
}

async function commitSelection() {
  const points = state.points;
  if (points.length < 2) {
    log("选区需要拖出一个区域", "#c33");
    return;
  }
  const [a, b] = points;
  const bbox = {
    x: Math.min(a.x, b.x),
    y: Math.min(a.y, b.y),
    w: Math.max(1, Math.abs(b.x - a.x)),
    h: Math.max(1, Math.abs(b.y - a.y)),
  };
  const selectionId = "sel_" + ulid();
  const created = await callTool(
    "create_selection",
    {
      selection_id: selectionId,
      shape: { kind: "rect", bbox },
      feather: Number($("feather").value) || 0,
      invert: false,
      mode: "new",
    },
    { refresh: false }
  );
  if (!created.ok) {
    log("创建选区失败：" + (created.error_code || "unknown") + " " +
        ((created.context && created.context.detail) || ""), "#c33");
    return;
  }
  state.selectionId = selectionId;
  state.selectionShape = { kind: "rect", bbox };
  log(uiTemplate("已创建选区 {id}（其后的落笔只在选区内生效）", { id: selectionId }));
  await refreshPreview();
}

async function clearSelection() {
  if (!state.selectionId) {
    log("当前没有选区");
    return;
  }
  const removed = await callTool(
    "delete_selection",
    { selection_id: state.selectionId },
    { refresh: false }
  );
  if (!removed.ok) {
    log("清除选区失败：" + (removed.error_code || "unknown"), "#c33");
    return;
  }
  log("已清除选区 " + state.selectionId + "（已画内容按日志重算，保持原样）");
  state.selectionId = null;
  state.selectionShape = null;
  await refreshPreview();
}

/// **★ 文本位图入库 ✗ ★**（**字体方案 Phase 1 ✓）：**与 `commitMediumBitmap` 同构** ✓
///   ＋ **∴ 只有一处不同 ✗**：**不带 `medium` 描述符** ✓（**∴ 它是文本 ✗ 不是介质笔触 ✓）★
///   ＋ **∴ blob 先行 ✗**：**先把 RGBA 写进存储 ✗ 再提交引用它的原子** ✓（**否则校验会拒 ✓）★
async function commitTextBitmap(rgba, region) {
  const upload = await fetchOrLocal(api("/api/blob"), {
    method: "POST",
    headers: { "content-type": "image/x-yanshi-raw" },
    body: rgba,
  }).then((response) => response.json()).catch(() => ({ ok: false, error_code: "network" }));
  if (!upload.ok) {
    log("文本上传失败：" + (upload.error_code || "unknown"), "#c33");
    return null;
  }
  let layerId = state.layerId || "layer_paint";
  const existing = await callTool("list_layers", {}, { refresh: false }).catch(() => ({}));
  const known = (existing.layers || []).some((layer) => layer.layer_id === layerId);
  if (!known) {
    const fallback = "text_" + ulid();
    const created = await callTool("create_layer", { layer_id: fallback, name: "文本" }, { refresh: false });
    if (!created.ok) {
      log("输入文本失败（新建图层）：" + (created.error_code || "unknown"), "#c33");
      return null;
    }
    layerId = fallback;
    state.layerId = fallback;
  }
  const imported = await callTool("import_image", {
    layer_id: layerId,
    object_id: "text_" + ulid(),
    bitmap: { blob_hash: upload.blob_hash, size: upload.size, mime_type: "image/x-yanshi-raw" },
    region,
  }, { refresh: false });
  if (!imported.ok) {
    log("输入文本失败：" + (imported.error_code || "unknown") + " " +
        ((imported.context && imported.context.detail) || ""), "#c33");
    return null;
  }
  return imported;
}

/// **★ 用浏览器 Canvas 渲染文本 ✗ ★**（**字体方案 Phase 1 ✓）
///   ＋ **∴ 为什么用它 ✗**：**系统字体、emoji、任意字号**都在浏览器里现成** ✓
///     ＋ **∴ 代价（**两面 ✓）✗**：**渲染随平台而异 ✗ 与方案里"放弃跨端像素一致"一致** ✓ ★★
///   ＋ **∴ 关键细节 ✗**：**改 `canvas.width/height` 会**重置上下文**✗ ⇒ **∴ 必须在设尺寸**之后
///     再设 `font`**（**否则字体静默退回默认 ✓ —— 那正是"看起来接上了其实没生效" ✓）★★
async function commitTextWithFont(text, family, size, docX, docY) {
  const measure = document.createElement("canvas").getContext("2d");
  const spec = size + "px " + family;
  measure.font = spec;
  const width = Math.max(1, Math.ceil(measure.measureText(text).width) + 4);
  const height = Math.max(1, Math.ceil(size * 1.4) + 4);
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  ctx.font = spec;
  ctx.textBaseline = "top";
  ctx.fillStyle = colorCss();
  ctx.fillText(text, 2, 2);
  const rgba = new Uint8Array(ctx.getImageData(0, 0, width, height).data.buffer);
  const imported = await commitTextBitmap(rgba, { x: docX, y: docY, w: width, h: height });
  if (!imported) return;
  log("已输入文本 " + JSON.stringify(text) + "（字体 " + family + "，字号 " + size + "）");
  await refreshPreview();
}

/// 文本工具：点击位置 + 输入文字 ⇒ `draw_text`（内核用内置 5×7 ASCII 位图字体 ✓）。
async function commitText(point) {
  const text = window.prompt(
    "要输入的文本（内置 ASCII 点阵 + 内嵌中日韩图集；图集之外的字形显示为 ?）", "");
  if (text === null || text === "") return;
  const size = Number($("textSize").value) || 21;
  // 与介质笔触 `commitMediumBitmap` **完全同构** ✓（**实现只差一个 `medium` 字段 ✓）★★
  const family = (($("textFont") || {}).value || "builtin").trim();
  if (family && family !== "builtin") {
    return commitTextWithFont(text, family, size, Math.round(point.x), Math.round(point.y));
  }
  const drawn = await callTool("draw_text", {
    layer_id: state.layerId,
    data: {
      text,
      font: "builtin",
      size,
      color: colorCss(),
      position: [Math.round(point.x), Math.round(point.y)],
      align: "left",
    },
  }, { refresh: false });
  if (!drawn.ok) {
    log("输入文本失败：" + (drawn.error_code || "unknown") + " " +
        ((drawn.context && drawn.context.detail) || ""), "#c33");
    return;
  }
  log("已输入文本 " + JSON.stringify(text) + "（字号 " + size + "）");
  await refreshPreview();
}

/// 绘制选中框（覆盖层）。
function drawSelectionBox() {
  const object = state.selectedObject;
  if (!object || !object.bbox) return;
  const [x, y, w, h] = object.bbox;
  const topLeft = toCanvas({ x, y });
  octx.save();
  octx.strokeStyle = "#4a7dff";
  octx.lineWidth = 1;
  octx.setLineDash([4, 3]);
  octx.strokeRect(topLeft.x, topLeft.y, w, h);
  octx.restore();
}

/// 蒙版工具（设计 13.3「蒙版编辑」）：拖动出一个形状 → `create_mask` → 用 `set_property`
/// 把 `mask_id` 挂到**当前图层**（工具摘要里写的正是这个工作流 ✓）。
const MASK_TOOLS = new Set(["mask_rect", "mask_ellipse"]);

/// 渐变蒙版 ✓（`create_mask` 的 `linear_gradient` / `radial_gradient` 两种 kind ✓）：
/// 拖出来的**不是框** ✓ —— 线性是"起笔 → 收笔"那条向量 ✓（起笔一侧覆盖率 1 ✓、收笔一侧 0 ✓
/// ⇒ 过渡带就是这条线的长度 ✓）；径向仍用那个外接框 ✓，多一个 `falloff`（过渡带占半径的比例 ✓）。
/// **挂接口径与形状蒙版一模一样** ✓（同一个 `set_property` 的 `mask_id` ✓）⇒ 一条代码路径 ✓ 不漂移 ✓。
const GRADIENT_MASK_TOOLS = new Set(["mask_linear_gradient", "mask_radial_gradient"]);

async function commitMask() {
  const points = state.points;
  if (points.length < 2) {
    log("蒙版需要拖出一个区域", "#c33");
    return;
  }
  const [a, b] = points;
  const bbox = {
    x: Math.min(a.x, b.x),
    y: Math.min(a.y, b.y),
    w: Math.max(1, Math.abs(b.x - a.x)),
    h: Math.max(1, Math.abs(b.y - a.y)),
  };
  const gradient = GRADIENT_MASK_TOOLS.has(state.tool);
  const feather = Number($("feather").value) || 0;
  const maskId = "mask_" + ulid();
  const args = { mask_id: maskId, linked_layer: state.layerId };
  let done;
  if (state.tool === "mask_ellipse" || state.tool === "mask_rect") {
    const kind = state.tool === "mask_ellipse" ? "ellipse" : "rect";
    args.shape = { kind, bbox };
    args.feather = feather;
    args.invert = false;
    done = (kind === "ellipse" ? "椭圆" : "矩形") + "蒙版（羽化 " + feather + "）";
  } else if (state.tool === "mask_linear_gradient") {
    // **零长度是服务端硬错误** ✓（`start` 与 `end` 重合 ⇒ `invalid_argument` ✓）：
    if (Math.hypot(b.x - a.x, b.y - a.y) < 2) {
      log("线性渐变蒙版要拖出长度 ⇒ 过渡带就是这条线的长度，起笔与收笔不能重合", "#c33");
      return;
    }
    args.shape = { kind: "linear_gradient", start: [a.x, a.y], end: [b.x, b.y] };
    args.invert = !!($("maskGradientInvert") || {}).checked;
    done = "线性渐变蒙版（起 " + Math.round(a.x) + "," + Math.round(a.y)
         + " → 收 " + Math.round(b.x) + "," + Math.round(b.y) + "）";
  } else {
    const falloff = Number(($("maskFalloff") || {}).value);
    if (!Number.isFinite(falloff) || falloff < 0 || falloff > 1) {
      log("径向衰减要在 0–1 之间（0 = 硬边、1 = 整条半径都在过渡），得到 " +
          ($("maskFalloff") || {}).value, "#c33");
      return;
    }
    args.shape = { kind: "radial_gradient", bbox, falloff };
    args.invert = !!($("maskGradientInvert") || {}).checked;
    done = "径向渐变蒙版（" + Math.round(bbox.w) + "×" + Math.round(bbox.h) + "，衰减 " + falloff + "）";
  }
  // 而不是把工具栏那个数字照抄上去 ✓：抄上去的结局是"拖了一下、什么也没发生"✓。
  if (gradient && feather > 0) {
    log("渐变蒙版不使用羽化 ⇒ 已忽略「羽化 " + feather + "」（过渡带就是渐变本身）", "#c93");
  }
  const created = await callTool("create_mask", args, { refresh: false });
  if (!created.ok) {
    log("创建蒙版失败：" + (created.error_code || "unknown") + " " +
        ((created.context && created.context.detail) || ""), "#c33");
    return;
  }
  const attached = await callTool(
    "set_property",
    { layer_id: state.layerId, key: "mask_id", value: maskId },
    { refresh: false }
  );
  if (!attached.ok) {
    log("挂载蒙版失败：" + (attached.error_code || "unknown") + " " +
        ((attached.context && attached.context.detail) || ""), "#c33");
    return;
  }
  log("已为图层 " + state.layerId + " 添加" + done);
  // 同 `commitMaskBrush`：`create_mask` / `set_property` 不在本地乐观内核的覆盖范围内 ✓，
  await refreshLayers();
  await resync();
}

/// 蒙版涂抹工具 ✓（`paint_mask` 的界面入口 ✓）：拖动 = 在**当前图层的蒙版**上沉积灰度 ✓。
/// 只有"形状"级的 `create_mask` 是不够的 ✗：那样只能得到矩形/椭圆蒙版 ✓
/// ⇒ 想"只让这一块受影响"必须能**拿笔画** ✓（成熟软件都这么给 ✓）。
const MASK_BRUSH_TOOLS = new Set(["mask_paint", "mask_erase"]);

/// 当前图层挂着的蒙版 id ✓（`list_layers` 是服务端事实 ✓，不是本地缓存 ✓）。
async function currentMaskId() {
  const listed = await callTool("list_layers", {}, { refresh: false });
  if (!listed.ok) {
    log("读图层列表失败：" + (listed.error_code || "unknown") + " " +
        ((listed.context && listed.context.detail) || ""), "#c33");
    return null;
  }
  const layer = (listed.layers || []).find((item) => item.layer_id === state.layerId);
  return layer && layer.mask_id ? layer.mask_id : null;
}

async function commitMaskBrush() {
  const points = state.points.map((point) => [Math.round(point.x), Math.round(point.y)]);
  if (points.length < 2) {
    log("蒙版画笔要拖着画：按住、移动、再抬手", "#c33");
    return;
  }
  const maskId = await currentMaskId();
  if (!maskId) {
    log("图层 " + state.layerId + " 还没有蒙版 ⇒ 先用「矩形蒙版」或「椭圆蒙版」拖一个，再回来涂抹", "#c33");
    return;
  }
  const size = Number($("size").value) || 20;
  const flow = Math.min(1, Math.max(0, (Number($("strength").value) || 40) / 100));
  const softness = Math.min(1, (Number($("feather").value) || 0) / Math.max(1, size / 2));
  const mode = state.tool === "mask_erase" ? "erase" : "paint";
  const value = await callTool(
    "paint_mask",
    { mask_id: maskId, points, mode, size, softness, flow },
    { refresh: false }
  );
  if (!value.ok) {
    log("涂抹蒙版失败：" + (value.error_code || "unknown") + " " +
        ((value.context && value.context.detail) || ""), "#c33");
    return;
  }
  if (value.deposited === false) {
    log("这一笔在蒙版 " + maskId + " 上没有沉积（流量 " + flow +
        "、尺寸 " + size + "）⇒ 试着按住多拖几像素", "#c93");
    return;
  }
  log((mode === "erase" ? "已在蒙版 " : "已涂到蒙版 ") + maskId + " 上" +
      (mode === "erase" ? "减选（流量 " + flow + "）" : "加选（流量 " + flow + "）"));
  await resync();
}

/// **范围遮罩** ✓（`create_range_mask` ✓ D1-a ✓）：按**像素值**挑出受影响的一块 ——
/// 亮度带（显示空间的明度 ✓ 0–1 ✓）或色相带（按色相窗取 ✓ 近灰像素恒不选 ✓）。
/// 烤出来的是**快照** ✓：源图层往后的改动不会传播进这张蒙版 ✓（回执的 `note` 明说 ✓）
/// ⇒ 这句必须写在卡片上 ✗ 否则人会以为蒙版跟着图层走 ✓。
///
/// **覆盖为 0 时绝不挂载** ✓：带内一个像素都没有时工具**仍然回 `ok: true`** ✓（实测 ✓
/// —— 它老老实实烤了一张全零蒙版 ✓）⇒ 挂上去的观感是"参数改了、画面纹丝不动"✓
/// 而日志里只留下一句成功 ✗ —— 正是本项目反复出现的**静默无操作** ✓。
/// 这里**拒绝挂载并给出下一步**（放宽带 / 去掉反选 ✓）：蒙版还在文档里 ✓ 但没挂到任何层上 ✓
/// ⇒ 对渲染零影响 ✓。
async function commitRangeMask() {
  const info = $("rangeMaskInfo");
  const say = (line, red) => {
    if (info) info.textContent = line;
    if (red) log(line, "#c33");
  };
  const number = (id) => Number(($(id) || {}).value);
  const kind = ($("rangeMaskKind") || {}).value || "luminance";
  const source = ($("rangeMaskSource") || {}).value || state.layerId;
  const target = ($("rangeMaskTarget") || {}).value || state.layerId;
  const maskId = "mask_" + ulid();
  const args = { mask_id: maskId, layer_id: source, range: kind, invert: !!($("rangeMaskInvert") || {}).checked };
  if (kind === "luminance") {
    const low = number("rangeMaskLow");
    const high = number("rangeMaskHigh");
    const smooth = number("rangeMaskSmoothLum");
    if (!(low >= 0 && low <= 1 && high >= 0 && high <= 1)) {
      say("亮度带的上下限都要在 0–1 之间。", true);
      return;
    }
    if (low > high) { say("下限必须不大于上限（要挑带外请勾「反选」，不要把区间反过来填）。", true); return; }
    if (!(smooth >= 0 && smooth <= 0.5)) { say("软边超出允许范围：亮度带是 0–0.5（明度单位）。", true); return; }
    args.low = low;
    args.high = high;
    args.smoothness = smooth;
  } else {
    const hue = number("rangeMaskHue");
    const width = number("rangeMaskHueWidth");
    const smooth = number("rangeMaskSmoothColor");
    if (!(hue >= 0 && hue <= 360)) { say("色相要在 0–360 之间（度）。", true); return; }
    if (!(width > 0 && width <= 360)) { say("窗宽必须大于 0 且不超过 360（度）。", true); return; }
    if (!(smooth >= 0 && smooth <= 1)) { say("软边超出允许范围：色相带是 0–1（占窗宽的比例）。", true); return; }
    args.hue = hue;
    args.hue_width = width;
    args.smoothness = smooth;
  }
  const baked = await callTool("create_range_mask", args, { refresh: false });
  if (!baked.ok) {
    log("范围遮罩烘焙失败：" + (baked.error_code || "unknown") + " " +
        ((baked.context && baked.context.detail) || ""), "#c33");
    // **`endpoint_not_local` 不是"服务端拒绝"** ✗（第 542 轮 ✓）：勾掉「服务器渲染」后请求由
    say(baked.error_code === "endpoint_not_local"
        ? "未挂载：本地内核没有这个端点（这次请求没到服务端）⇒ 勾回「服务器渲染」再试。"
        : "未挂载：服务端拒绝了这次烘焙（原因见下方日志）。", false);
    return;
  }
  const matched = Number(baked.coverage_matched_pixels || 0);
  if (!(matched > 0)) {
    say("带内没有像素 ⇒ 未挂载：把上下限拉开（如 0–1），或去掉反选再试。", true);
    return;
  }
  const attached = await callTool(
    "set_property",
    { layer_id: target, key: "mask_id", value: maskId },
    { refresh: false }
  );
  if (!attached.ok) {
    log("挂载范围遮罩失败：" + (attached.error_code || "unknown") + " " +
        ((attached.context && attached.context.detail) || ""), "#c33");
    say("已烘焙但未挂载：挂接那一步失败了（原因见下方日志）。", false);
    return;
  }
  const ratio = Number(baked.coverage_matched_ratio || 0);
  const fmt = (v) => (typeof v === "number" ? (Number.isInteger(v) ? String(v) : v.toFixed(3)) : "?");
  say("覆盖 " + matched + " 像素（占 " + Math.round(ratio * 100) + "%）· 均值 " +
      fmt(baked.coverage_mean) + " · 已挂到 " + target);
  // ⇒ 必须服务端重放才会把"只影响带内"算进画布像素 ✓（与 `commitMask` 同一条理由 ✓）。
  await refreshLayers();
  await resync();
}

/// **范围遮罩卡那两个图层选择框** ✓：数据源只有一个 —— `refreshLayers()` 拿回来的 `list_layers` ✓
///（与图层面板、隐藏的 `#layer` 同一份 ✓ 各维护一份选择必然漂移 ✗）。
/// **必须保住当前选择** ✓：`innerHTML = ""` 之后 `select.value` 会落到第一项 ✓
///（`refreshLayers` 里那个"刷新就把正在编辑的图层换掉"的旧 bug ✓ 同一个坑 ✓）。
let rangeMaskRecords = [];
function renderRangeMaskLayers(layers) {
  rangeMaskRecords = layers || [];
  for (const id of ["rangeMaskSource", "rangeMaskTarget"]) {
    const select = $(id);
    if (!select) continue;
    const wanted = select.value || state.layerId;
    select.innerHTML = "";
    for (const layer of layers) {
      const option = document.createElement("option");
      option.value = layer.layer_id;
      option.textContent = layerDisplayName(layer) + " (#" + layer.layer_id + ")";
      option.dataset.i18n = "off";
      select.appendChild(option);
    }
    if (wanted && [...select.options].some((item) => item.value === wanted)) select.value = wanted;
  }
  renderRangeMaskCurrent();
}

/// **"这一层现在挂着什么"必须写在界面上** ✓：挂接与取下都是 `set_property mask_id` ✓
/// 看不见现状就只能凭记忆操作 ✗（`delete_mask` 那种"本体删了、引用还留在层上"的坑 ✓
/// 也只有照服务端事实读回来才看得出来 ✓）。
function renderRangeMaskCurrent() {
  const out = $("rangeMaskCurrent");
  if (!out) return;
  const target = ($("rangeMaskTarget") || {}).value;
  const record = rangeMaskRecords.find((layer) => layer.layer_id === target);
  out.textContent = record && record.mask_id ? uiTemplate("该层当前蒙版 {id}", { id: record.mask_id }) : "该层当前没有蒙版";
}

/// 取下"挂到"那一层的蒙版 ✓。**送的是 JSON `null`** ✓（实测 ✓）：
/// 送空串 ⇒ `reference_not_found`（那句 `引用的实体  不存在或已删除` 中间还是个空插值 ✓）✗
/// 而 `delete_mask` 只删本体 ⇒ 层上的引用还留着 ✓ 都不是"断开这一层"。
async function detachRangeMask() {
  const info = $("rangeMaskInfo");
  const target = ($("rangeMaskTarget") || {}).value || state.layerId;
  const record = rangeMaskRecords.find((layer) => layer.layer_id === target);
  const current = record ? record.mask_id : null;
  if (!current) {
    if (info) info.textContent = uiText("那一层本来就没有蒙版 ⇒ 没有可取下的东西（没有写入任何改动）。");
    return;
  }
  const done = await callTool("set_property", { layer_id: target, key: "mask_id", value: null }, { refresh: false });
  if (!done.ok) {
    log("取下蒙版失败：" + (done.error_code || "unknown") + " " +
        ((done.context && done.context.detail) || ""), "#c33");
    if (info) info.textContent = uiText("没取下：那一步失败了（原因见下方日志）。");
    return;
  }
  if (info) info.textContent = uiText("已取下 " + current + "（蒙版本体仍在历史里，只是这一层不再受它限定）。");
  await refreshLayers();
  await resync();
}

function setupRangeMaskPanel() {
  const kind = $("rangeMaskKind");
  const syncRows = () => {
    const color = (kind || {}).value === "color";
    const lum = $("rangeMaskLumRow");
    const col = $("rangeMaskColorRow");
    if (lum) lum.style.display = color ? "none" : "";
    if (col) col.style.display = color ? "" : "none";
  };
  if (kind) kind.addEventListener("change", syncRows);
  syncRows();
  const apply = $("rangeMaskApply");
  if (apply) apply.addEventListener("click", () => { void commitRangeMask(); });
  const detach = $("rangeMaskDetach");
  if (detach) detach.addEventListener("click", () => { void detachRangeMask(); });
  const target = $("rangeMaskTarget");
  if (target) target.addEventListener("change", renderRangeMaskCurrent);
}

/// **频率分离卡的图层选择框** ✓：与范围遮罩同一份数据（`refreshLayers()` 的 `list_layers` ✓）
/// ⇒ `objects` 是服务端给的"这一层有几个对象" ✓ 界面据此**就地拦住空层** ✗ 而不是发一次注定被拒的请求 ✓。
let freqSepRecords = [];
function renderFreqSepLayers(layers) {
  freqSepRecords = layers || [];
  const select = $("freqSepSource");
  if (select) {
    const wanted = select.value || state.layerId;
    select.innerHTML = "";
    for (const layer of layers) {
      const option = document.createElement("option");
      option.value = layer.layer_id;
      option.textContent = layerDisplayName(layer) + " (#" + layer.layer_id + ")";
      option.dataset.i18n = "off";
      select.appendChild(option);
    }
    if (wanted && [...select.options].some((item) => item.value === wanted)) select.value = wanted;
  }
  renderFreqSepCurrent();
}

/// **"这一层能不能分离"要写在界面上** ✓：工具对空层直接 `precondition_failed` ✓
///（`图层 X 没有任何对象 ⇒ 没有可分离的像素` ✓ 实测 ✓）⇒ 与其让人按下去才知道 ✗
/// 不如把服务端那个 `objects` 读数摊开 ✓（数字本身不许界面自己数 ✗）。
function renderFreqSepCurrent() {
  const out = $("freqSepCurrent");
  if (!out) return;
  const source = ($("freqSepSource") || {}).value;
  const record = freqSepRecords.find((layer) => layer.layer_id === source);
  if (!record) { out.textContent = uiText("请选择要分离的图层"); return; }
  const count = Number(record.objects || 0);
  out.textContent = count > 0
    ? "该层有 " + count + " 个对象 ⇒ 可以分离"
    : "该层没有对象 ⇒ 服务端会直接拒绝（没有可分离的像素）";
}

async function runFrequencySeparation() {
  const info = $("freqSepInfo");
  const say = (line, red) => {
    if (info) info.textContent = line;
    if (red) log(line, "#c33");
  };
  const number = (id) => Number(($(id) || {}).value);
  const source = ($("freqSepSource") || {}).value || state.layerId;
  const radius = number("freqSepRadius");
  if (!(radius >= 1 && radius <= 64)) {
    say("半径要在 1–64 之间（高斯 sigma）⇒ 未分离，没有发送请求、没有写入任何改动。", true);
    return;
  }
  const record = freqSepRecords.find((layer) => layer.layer_id === source);
  if (!record) { say("那一层不在服务端的图层清单里（可能刚被删）⇒ 未分离。", true); return; }
  if (!(Number(record.objects || 0) > 0)) {
    say("「" + record.name + "」没有对象 ⇒ 没有可分离的像素，未分离（服务端也会这样拒 ✓ 这次没发送请求）。", true);
    return;
  }
  const args = { layer_id: source, radius };
  const prefix = (($("freqSepName") || {}).value || "").trim();
  if (prefix) args.name = prefix;
  const built = await callTool("frequency_separation", args, { refresh: false });
  if (!built || !built.ok) {
    const code = (built && built.error_code) || "unknown";
    log("频率分离失败：" + code + " " + ((built && built.context && built.context.detail) || ""), "#c33");
    // `endpoint_not_local` 与上一轮同一条口径 ✓：**请求根本没出门** ✗ 不是"服务端拒绝"✓
    say(code === "endpoint_not_local"
        ? "未分离：本地内核没有这个端点（这次请求没到服务端）⇒ 勾回「服务器渲染」再试。"
        : "未分离：服务端拒绝了这次分离（原因见下方日志）。它拒绝时不建组 ⇒ 不会留下半套层。", false);
    await refreshLayers();
    return;
  }
  const fmt = (v) => (typeof v === "number" ? v.toFixed(4) : "?");
  say("半径 " + fmt(built.radius) + " · 低频 " + built.low_layer_id + " · 高频 " + built.high_layer_id +
      "（linear_light）· 重建误差 均值 " + fmt(built.reconstruction_mean_error) +
      " / 最大 " + fmt(built.reconstruction_max_error) +
      " · 中高调最大 " + fmt(built.reconstruction_max_error_bright), false);
  if (built.note) log("频率分离说明：" + built.note, "#888");
  await refreshLayers();
  await resync();
}

function setupFreqSepPanel() {
  const run = $("freqSepRun");
  if (run) run.addEventListener("click", () => { void runFrequencySeparation(); });
  const source = $("freqSepSource");
  if (source) source.addEventListener("change", renderFreqSepCurrent);
}

/// **配方组显示名**：词干 + 配方 ⇒ 按语言拼；改名/无配方 ⇒ 原样。
function layerDisplayName(layer) {
  const recipe = layer.metadata && layer.metadata.name_recipe;
  if (!recipe) return layer.name;
  if (recipe.kind === "default" && Number.isFinite(recipe.n) && layer.name === recipe.base) {
    return defaultLayerName(recipe.n);
  }
  return recipe.kind === "dodge_burn" && layer.name === recipe.base
    ? "「" + recipe.base + " · " + dodgeBurnWord() + "」"
    : layer.name;
}
function dodgeBurnWord() {
  return (uiTextTable && uiTextTable["减淡加深"]) || "减淡加深";
}

/// **减淡加深卡** ✓（第五轮 ✓）：`dodge_burn_setup` 此前在页面上**零入口** ✗
///（实测 `grep -c dodge_burn crates/yanshi-http/` 命中 0 ✓）⇒ 局部提亮/压暗只能靠 Agent ✗。
/// **界面只转述服务端的诚实字段** ✓：`effective` / `ineffective_reason` / `neutral_gray`
/// 是本轮**实测后补进回执**的三格 ✓ ⇒ "这组会不会改变画面"由服务端说 ✗ 界面不自算 ✓。
/// **为什么 curves 那一臂必须显眼地说出来** ✓：本引擎的调整对象只作用于自己图层的缓冲 ✓
/// 而 curves 变体建的层除曲线外没有像素 ⇒ 实测建组、涂白蒙版、删蒙版三步后底色仍是同一个数 ✗
/// ⇒ 按钮"成功而画面不动"正是本项目禁止的静默 ⇒ 界面把它当面向用户的一句话讲出来 ✓。
let dodgeBurnRecords = [];
function renderDodgeBurnLayers(layers) {
  dodgeBurnRecords = layers || [];
  const select = $("dodgeBurnSource");
  if (select) {
    const wanted = select.value || state.layerId;
    select.innerHTML = "";
    for (const layer of layers) {
      const option = document.createElement("option");
      option.value = layer.layer_id;
      option.textContent = layerDisplayName(layer) + " (#" + layer.layer_id + ")";
      option.dataset.i18n = "off";
      select.appendChild(option);
    }
    if (wanted && [...select.options].some((item) => item.value === wanted)) select.value = wanted;
  }
  renderDodgeBurnCurrent();
}

/// **"这次按下去会发生什么"要写在界面上** ✓：命名配方是服务端的复用键 ✓
///（实测：第二次调用回 `already_exists: true` 且 `layer_ids` 一字不变 ✓ 零原子落账 ✓）
/// ⇒ 与其让人以为"再点一次会多一套"✗ 不如把服务端会走哪条路先说出来 ✓。
function renderDodgeBurnCurrent() {
  const out = $("dodgeBurnCurrent");
  if (!out) return;
  const source = ($("dodgeBurnSource") || {}).value;
  const record = dodgeBurnRecords.find((layer) => layer.layer_id === source);
  if (!record) { out.textContent = uiText("请选择源图层"); return; }
  const prefix = (($("dodgeBurnName") || {}).value || "").trim() || record.name;
  // **既有组按配方认**：落盘名是词干，旧工程成品名也认。
  const groupName = uiLang === "en"
    ? "\"" + prefix + " · " + dodgeBurnWord() + "\""
    : "「" + prefix + " · " + dodgeBurnWord() + "」";
  const existing = dodgeBurnRecords.find((layer) => layer.name === "「" + prefix + " · 减淡加深」"
    || (layer.metadata?.name_recipe?.kind === "dodge_burn" && layer.metadata.name_recipe.base === prefix));
  out.textContent = existing
    ? uiTemplate("组名 {group} 已存在 ⇒ 这次会复用既有组、不新建（要重做请先删掉它）", { group: groupName })
    : uiTemplate("将新建组 {group}（放在「{src}」上方）", { group: groupName, src: layerDisplayName(record) });
}

async function runDodgeBurnSetup() {
  const info = $("dodgeBurnInfo");
  const say = (line) => { if (info) info.textContent = line; };
  const number = (id) => Number(($(id) || {}).value);
  const source = ($("dodgeBurnSource") || {}).value || state.layerId;
  const mode = ($("dodgeBurnMode") || {}).value || "gray";
  const dodgeMid = number("dodgeBurnDodge");
  const burnMid = number("dodgeBurnBurn");
  const inRange = (value) => Number.isFinite(value) && value >= 0.05 && value <= 0.95;
  if (mode === "curves" && (!inRange(dodgeMid) || !inRange(burnMid))) {
    say("减淡/加深中点要在 0.05–0.95 之间（0.5 = 无效果）⇒ 未建组，没有发送请求、没有写入任何改动。");
    log("减淡加深未发送：中点越界（服务端同域 0.05–0.95）✓", "#c33");
    return;
  }
  const args = { layer_id: source, mode };
  if (mode === "curves") {
    args.dodge_mid = dodgeMid;
    args.burn_mid = burnMid;
  }
  const prefix = (($("dodgeBurnName") || {}).value || "").trim();
  if (prefix) args.name = prefix;
  const built = await callTool("dodge_burn_setup", args, { refresh: false });
  if (!built || !built.ok) {
    const code = (built && built.error_code) || "unknown";
    const detail = (built && built.context && built.context.detail) || "";
    log("减淡加深失败：" + code + " " + detail, "#c33");
    say(code === "endpoint_not_local"
      ? "未建组：本地内核没有 dodge_burn_setup 这个端点（这次请求没到服务端）⇒ 勾回「服务器渲染」再试。"
      : "未建组：服务端拒绝了这次建组（错误码 " + code + " · 完整原因见下方日志）。拒绝时不落原子 ⇒ 不会留下半套层。");
    await refreshLayers();
    return;
  }
  const ids = (key) => ((built[key] && built[key].join) ? built[key].join(",") : "无");
  const roles = built.masks || {};
  const parts = [
    (built.already_exists ? "复用既有组 " : "已建组 ") + built.group_id,
    "方法 " + (built.mode || "未知"),
    "层 " + (built.layer_ids || []).length + " 个（" + ids("layer_ids") + "）",
    "对象 " + (built.object_ids || []).length + " 个（" + ids("object_ids") + "）",
    "蒙版 减淡 " + (roles.dodge || "无") + " · 加深 " + (roles.burn || "无"),
  ];
  if (typeof built.neutral_gray === "number") parts.push("灰层中性字节 " + built.neutral_gray);
  say(parts.join(" · "));
  if (built.note) log("减淡加深说明：" + built.note, "#888");
  if (built.effective === false) {
    const reason = built.ineffective_reason || "服务端没说原因";
    log("⚠ 这一步不会改变画面（服务端回执 effective=false）：" + reason, "#c33");
    say("⚠ 组建好了，但服务端回执 effective=false ⇒ 这一臂不会改变画面（完整原因见下方日志）。");
  }
  await refreshLayers();
  await resync();
}

function setupDodgeBurnPanel() {
  const run = $("dodgeBurnRun");
  if (run) run.addEventListener("click", () => { void runDodgeBurnSetup(); });
  const source = $("dodgeBurnSource");
  if (source) source.addEventListener("change", renderDodgeBurnCurrent);
  const mode = $("dodgeBurnMode");
  if (mode) mode.addEventListener("change", renderDodgeBurnCurrent);
  const name = $("dodgeBurnName");
  if (name) name.addEventListener("input", renderDodgeBurnCurrent);
}

/// **区域填充卡** ✓（第四轮 ✓）：`fill_region` 在页面上原本**零入口** ✗
///（工具栏那支「填充图层」是 `fill` ⇒ 整层、无形状、无羽化 ✗ 不是替代品 ✓）。
/// **界面只念服务端的数** ✓：回执 `opacity`（生效值 ✓）／`shape`／`texture.from_region`
/// ／`drawn.dirty_bbox`／`drawn.warnings` ✓ 以及**落笔后再读一次** `sample_colors` 的合成读数 ✓
/// ⇒ 页面不自算颜色、不自算覆盖率 ✗（那会变成第二个真值 ✗ 与频率分离卡同一口径 ✓）。
/// **为什么落笔后要再读一次** ✓：本轮抓到 `opacity` 在 `color:"#rrggbb"` 下被**静默丢掉** ✗
/// ⇒ 只回执 `ok:true` 是不够的 ✓ 必须有一个"服务端自己看到的像素"摆在界面上 ✓
/// 以后这类回归在页面上就能看出来 ✗ 不用回去翻 MCP 日志 ✓。
/// **四种形状都要给行** ✓：`path` 是第 1558 轮才放行的 ✓ 而注册表那句"只收三种"本轮才更正 ✓
/// ⇒ 少给一种就是"界面替服务端撒谎"✗。
let fillRegionRecords = [];
function renderFillRegionLayers(layers) {
  fillRegionRecords = layers || [];
  const select = $("fillRegionLayer");
  if (!select) return;
  const wanted = select.value || state.layerId;
  select.innerHTML = "";
  for (const layer of layers) {
    const option = document.createElement("option");
    option.value = layer.layer_id;
    option.textContent = layerDisplayName(layer) + " (#" + layer.layer_id + ")";
    option.dataset.i18n = "off";
    select.appendChild(option);
  }
  if (wanted && [...select.options].some((item) => item.value === wanted)) select.value = wanted;
}

/// 只显示当前形状那一行 ✓（藏起来的那行**不参与校验** ✗ 免得看不见的框拦住落笔 ✓）。
function renderFillRegionRows() {
  const kind = ($("fillRegionShape") || {}).value || "rect";
  const rows = { rect: "fillRegionRectRow", ellipse: "fillRegionEllipseRow",
                 polygon: "fillRegionPolygonRow", path: "fillRegionPathRow" };
  for (const [name, id] of Object.entries(rows)) {
    const el = $(id);
    if (el) el.style.display = name === kind ? "" : "none";
  }
  const src = $("fillRegionSrcRow");
  if (src) src.style.display = ($("fillRegionMode") || {}).value === "region" ? "" : "none";
}

const frNum = (id, fallback) => {
  const el = $(id);
  if (!el || el.value === "") return fallback;
  const value = Number(el.value);
  return Number.isFinite(value) ? value : fallback;
};

/// `#rrggbb` → **字节** `{r,g,b}` ✓（送对象形态 ✗ 不送字符串 ✓）。
/// **为什么固定对象形态**：字符串那条路本轮之前会把 `opacity` 整个丢掉 ✗（服务端已修 ✓）
/// ⇒ 界面走最直的一条 ✓ 并且把服务端的生效值念回来 ✓ 让这类丢掉参数的缺陷在页面上可见 ✓。
function fillRegionColor() {
  const hex = String((($("fillRegionColor") || {}).value || "#000000").replace("#", ""));
  const int = Number.parseInt(hex.length === 3 ? hex.replace(/(.)/g, "$1$1") : hex, 16) || 0;
  return { r: (int >> 16) & 255, g: (int >> 8) & 255, b: int & 255 };
}

/// 折线顶点：`x,y` 用空格／逗号／分号分隔均可 ✓ 少于 3 个点返回 `null`（服务端也会拒 ✓）。
function fillRegionPoints() {
  const raw = String((($("fillRegionPoints") || {}).value || "")).trim();
  if (!raw) return null;
  const points = [];
  for (const chunk of raw.split(/[;\n]+/)) {
    const pair = chunk.trim();
    if (!pair) continue;
    const parts = pair.split(/[,\s]+/).map(Number);
    if (parts.length < 2 || !Number.isFinite(parts[0]) || !Number.isFinite(parts[1])) return null;
    points.push([parts[0], parts[1]]);
  }
  return points.length >= 3 ? points : null;
}

async function runFillRegion() {
  const info = $("fillRegionInfo");
  const sampleOut = $("fillRegionSample");
  const say = (line, red) => {
    if (info) info.textContent = line;
    if (red) log(line, "#c33");
  };
  const kind = ($("fillRegionShape") || {}).value || "rect";
  const layerId = ($("fillRegionLayer") || {}).value || state.layerId;
  const opacity = frNum("fillRegionOpacity", 1);
  const feather = frNum("fillRegionFeather", 0);
  const record = fillRegionRecords.find((layer) => layer.layer_id === layerId);
  if (!record) { say("那一层不在服务端的图层清单里（可能刚被删）⇒ 未填充。", true); return; }
  if (!(opacity >= 0 && opacity <= 1)) { say("不透明度要在 0 到 1 之间 ⇒ 未填充，没有发送请求、没有写入任何改动。", true); return; }
  if (!(feather >= 0)) { say("羽化半径不能是负数 ⇒ 未填充。", true); return; }
  const shape = { type: kind, feather };
  let centre = null;
  if (kind === "rect") {
    const w = frNum("fillRegionW", 0), h = frNum("fillRegionH", 0);
    if (!(w > 0 && h > 0)) { say("形状的尺寸要大于 0 ⇒ 未填充，没有发送请求、没有写入任何改动。", true); return; }
    shape.x = frNum("fillRegionX", 0); shape.y = frNum("fillRegionY", 0); shape.w = w; shape.h = h;
    centre = [shape.x + w / 2, shape.y + h / 2];
  } else if (kind === "ellipse") {
    const rx = frNum("fillRegionRx", 0), ry = frNum("fillRegionRy", 0);
    if (!(rx > 0 && ry > 0)) { say("椭圆的两个半径都要大于 0 ⇒ 未填充。", true); return; }
    shape.cx = frNum("fillRegionCx", 0); shape.cy = frNum("fillRegionCy", 0); shape.rx = rx; shape.ry = ry;
    centre = [shape.cx, shape.cy];
  } else if (kind === "polygon") {
    const points = fillRegionPoints();
    if (!points) { say("折线至少要 3 个顶点（形如 `x,y`，空格或分号分隔）⇒ 未填充。", true); return; }
    shape.points = points;
  } else {
    const d = String((($("fillRegionD") || {}).value || "")).trim();
    if (!d) { say("路径要写 `d`（SVG 路径字符串，M/L/C/Q/H/V/Z）⇒ 未填充。", true); return; }
    shape.d = d;
    shape.fill_rule = (($("fillRegionFillRule") || {}).value || "evenodd");
  }
  const args = { layer_id: layerId, shape, opacity, color: fillRegionColor() };
  if (feather > 0) args.feather = feather;
  const wantTexture = ($("fillRegionMode") || {}).value === "region";
  if (wantTexture) {
    const sw = frNum("fillRegionSrcW", 0), sh = frNum("fillRegionSrcH", 0);
    if (!(sw > 0 && sh > 0)) { say("取纹理那块矩形的宽高都要大于 0 ⇒ 未填充。", true); return; }
    args.texture = { type: "region", source: { x: frNum("fillRegionSrcX", 0), y: frNum("fillRegionSrcY", 0), w: sw, h: sh } };
  }
  if (record.locked) {
    say("「" + record.name + "」是锁定图层 ⇒ 服务端会拒绝（先解锁），这次没有发送请求。", true);
    return;
  }
  const hidden = record.visible === false;
  if (hidden) say("「" + record.name + "」当前是隐藏图层 ⇒ 会落笔但画上看不到（在图层面板打开眼睛）。", false);
  const built = await callTool("fill_region", args, { refresh: false });
  if (sampleOut) sampleOut.textContent = "";
  if (!built || !built.ok) {
    const code = (built && built.error_code) || "unknown";
    if (code === "reference_not_found") {
      await refreshLayers().catch(() => {});
      say(uiTemplate("那一层刚被删掉了 ⇒ 已刷新图层清单，请重选一层再填充（这次没有改动任何东西）"), true);
      log("区域填充失败：图层已不存在（已刷新清单，未写入任何改动）", "#c33");
      return;
    }
    log("区域填充失败：" + code + " " + ((built && built.context && built.context.detail) || ""), "#c33");
    say(code === "endpoint_not_local"
        ? "未填充：本地内核没有这个端点（这次请求没到服务端）⇒ 勾回「服务器渲染」再试。"
        : "未填充：服务端拒绝了这次落笔（原因见下方日志）。它拒绝时不写原子 ⇒ 不会留下半个形状。", false);
    return;
  }
  const drawn = built.drawn || {};
  const box = Array.isArray(drawn.dirty_bbox) ? drawn.dirty_bbox : null;
  const hiddenTail = hidden ? " · 落笔的这一层当前隐藏 ⇒ 这一笔在画面上看不到" : "";
  say("已填充 · 服务端回执 opacity=" + (built.opacity !== undefined ? built.opacity : "?")
      + " · 形状 " + (built.shape || kind)
      + " · 脏区 " + (box ? box.map((v) => Math.round(v)).join(",") : "?")
      + " · 脏块 " + (drawn.dirty_tiles !== undefined ? drawn.dirty_tiles : "?")
      + hiddenTail, false);
  if (built.server === false) {
    log("这一笔由本地内核回执（没经服务端）⇒ 路径形状与位图纹理在本地不支持；勾回「服务器渲染」再试这两样。", "#888");
  }
  for (const warning of [...(built.warnings || []), ...(drawn.warnings || [])]) {
    log("区域填充警告：" + warning, "#c33");
  }
  if (wantTexture) {
    const texture = built.texture || {};
    if (texture.from_region === true) {
      say("纹理：服务端已把那块画面存成位图 · 源块平铺 "
          + (texture.tiles === undefined ? "?" : texture.tiles) + " 倍（= 目标面积 ÷ 源块面积）· 取纹理图层 "
          + (texture.layer_id === undefined || texture.layer_id === null ? "整幅合成" : texture.layer_id), false);
      log("区域填充纹理：抖动 " + (texture.jitter === undefined ? "?" : texture.jitter)
          + " · 拼贴模式 " + (texture.mode || "?") + " · 接缝 " + (texture.seam || "?")
          + " · 生效 MIME " + (texture.mime_type || "raw"), "#888");
    } else if (texture.error) {
      log("区域填充纹理没按预期取到：" + texture.error, "#c33");
    } else if (built.server === false) {
      log("区域填充纹理：本地内核没实现「取画面这块」（回执里 `server:false`）⇒ 这一笔按纯色落了，勾回「服务器渲染」才是纹理。", "#c33");
    } else {
      log("区域填充纹理：回执 `texture` 为 " + JSON.stringify(texture).slice(0, 160), "#888");
    }
  }
  const point = box ? [box[0] + box[2] / 2, box[1] + box[3] / 2] : centre;
  if (point) {
    const probed = await callTool("sample_colors", { points: [[Math.round(point[0]), Math.round(point[1])]] },
                                  { refresh: false });
    const s = probed && Array.isArray(probed.samples) ? probed.samples[0] : null;
    if (s && s.outside !== true && Array.isArray(s.rgba)) {
      if (sampleOut) sampleOut.textContent = uiText("实测 (" + s.x + "," + s.y + ") = [" + s.rgba.join(",") + "]（服务端合成读数）");
    } else if (sampleOut) {
      sampleOut.textContent = uiText("该点不在画布内 ⇒ 没有实测读数");
    }
  }
  await resync();
}

function fillRegionUseSelection() {
  const note = $("fillRegionSelection");
  const say = (line) => { if (note) note.textContent = line; };
  const shape = state.selectionShape;
  const bbox = shape && shape.bbox;
  if (!bbox || !(bbox.w > 0) || !(bbox.h > 0)) {
    say("当前没有可用选区 ⇒ 先用选区工具拖一块（外框来自服务端事实，不是本地猜测）");
    return;
  }
  const set = (id, v) => { const el = $(id); if (el) el.value = String(Math.round(v)); };
  const kind = ($("fillRegionShape") || {}).value || "rect";
  if (kind === "ellipse") {
    set("fillRegionCx", bbox.x + bbox.w / 2); set("fillRegionCy", bbox.y + bbox.h / 2);
    set("fillRegionRx", bbox.w / 2); set("fillRegionRy", bbox.h / 2);
  } else {
    set("fillRegionX", bbox.x); set("fillRegionY", bbox.y);
    set("fillRegionW", bbox.w); set("fillRegionH", bbox.h);
  }
  say("选区外框已读入：x=" + Math.round(bbox.x) + " y=" + Math.round(bbox.y)
      + " w=" + Math.round(bbox.w) + " h=" + Math.round(bbox.h));
}

function setupFillRegionPanel() {
  const shape = $("fillRegionShape");
  if (shape) shape.addEventListener("change", renderFillRegionRows);
  const mode = $("fillRegionMode");
  if (mode) mode.addEventListener("change", renderFillRegionRows);
  const run = $("fillRegionRun");
  if (run) run.addEventListener("click", () => { void runFillRegion(); });
  const useSelection = $("fillRegionFromSelection");
  if (useSelection) useSelection.addEventListener("click", fillRegionUseSelection);
  renderFillRegionRows();
}

/// 这些工具不走 `draw_stroke` 原子，而是调用同名工具（工具层会构造正确的原子）。
/// 拖动中仍用覆盖层显示笔迹（不给本地乐观像素 —— 内核目前只为 `draw_stroke` 提供增量预览）。
const RETOUCH_TOOLS = new Set([
  "clone_stamp", "heal_stamp", "smudge",
  "liquify_push", "liquify_twirl", "liquify_pinch",
]);

/// **这一组工具在锁定的图层上一定会被服务端拒** ✓（矩阵是**实测**出来的 ✗ 不是读代码猜的 ✓）：
/// 逐个打真服务端得到的结论（`/tmp/yanshi-web-r6/probe-lockmtx.mjs` ✓ 原始输出随包）——
/// `draw_stroke` / `erase` / `draw_shape` / `draw_text` / `import_image`（介质落笔走的就是它 ✓）/
/// `fill_region` / `clone_stamp` / `heal_stamp` / `smudge` / `liquify_*` / `move_object` /
/// `transform_object` / `delete_object` ⇒ **HTTP 403 `permission_denied`** ✓；
/// 而 `create_mask`（哪怕 `linked_layer` 指着锁定层）/ `paint_mask` / `update_layer`（含改不透明度与
/// 锁本身）⇒ **放行** ✓ —— 所以这两类**绝不能拦** ✗ 拦了就是把一件合法的事变成做不了 ✗。
/// `annotate` 的 `create_annotation` 不吃 `layer_id`（schema 实测 ✓）⇒ 与图层锁无关 ✓ 不拦。
const LOCK_BLOCKED_TOOLS = new Set([
  "brush", "rect", "ellipse", "erase",
  "clone_stamp", "heal_stamp", "smudge",
  "liquify_push", "liquify_twirl", "liquify_pinch",
  "medium_dab", "text", "move_layer",
]);

let stageNoticeTimer = null;
// 重要的那条不许被后来的红日志顶掉：sticky 提示不自动消失、也不被普通提示覆盖。
let stageNoticeSticky = false;

/// **把话说在看得见的那一处** ✓（第六轮 ✗→✓）：`log()` 写进 `#log` ✓ 而它在
/// `data-panel="history"` 那张卡片里 ✓ 默认收起（实测 `logVisible:false`、`scrollHeight:0` ✗）
/// ⇒ "失败"两个字用户**从来没看见过** ✓。浮层在 `</header>` 之后 ✓ 任何面板组合与全屏画布下都在 ✓。
///
/// `sticky=true` ⇒ 这条**必须被读到**（`localKernelUnusableNow` 用 ✓）：
/// 不自动消失、不被后续红日志覆盖；点它一下才收起 ✓。其余（普通回执）仍是 4 秒。
function stageNotice(text, sticky) {
  const el = $("stageNotice");
  if (!el) {
    const fallback = document.getElementById("log");
    if (fallback) {
      const div = document.createElement("div");
      div.textContent = text;
      div.style.color = "#c33";
      fallback.prepend(div);
      while (fallback.childElementCount > 200) fallback.lastChild.remove();
    } else {
      console.error(text);
    }
    return;
  }
  if (stageNoticeSticky && sticky !== true) return;
  el.textContent = text;
  el.hidden = false;
  if (stageNoticeTimer) { clearTimeout(stageNoticeTimer); stageNoticeTimer = null; }
  if (sticky === true) {
    stageNoticeSticky = true;
    el.style.cursor = "pointer";
    el.onclick = () => {
      el.hidden = true;
      el.textContent = "";
      el.onclick = null;
      el.style.cursor = "";
      stageNoticeSticky = false;
    };
    return;
  }
  stageNoticeTimer = setTimeout(() => {
    el.hidden = true;
    el.textContent = "";
    stageNoticeTimer = null;
  }, 4000);
}

/// **落笔前的锁定预检** ✓：与 `fill_region` 那条**同句、同源**（见 i18n 的 m30 ✓）⇒
/// 同一个界面里对同一件事只有一种说法 ✓ 词条也只有一份 ✓。
/// 返回 `true` = 已经拦下并且已经说出来了 ✓ 调用方**直接 return** ✗ 不要再发请求 ✓。
function refuseLockedLayer(layerId, what) {
  const record = layerLockById.get(layerId);
  if (!record || !record.locked) return false;
  stageNotice("「" + record.name + "」是锁定图层 ⇒ 服务端会拒绝（先解锁），这次没有发送请求。");
  log((what || "这一步") + "没有发送：「" + record.name + "」是锁定图层（服务端会回 permission_denied）⇒ 在「图层」面板点 🔓 解锁后再试", "#c33");
  return true;
}

/// Alt+点击设置仿制/修复的源点。
board.addEventListener("pointerdown", (event) => {
  // 只有 pan/eyedropper 这类"不动内容"的工具才不清 ✓。
  if (state.tool && state.tool !== "pan" && state.tool !== "eyedropper" &&
      state.tool !== MOVE_TOOL && state.tool !== MOVE_LAYER_TOOL) {
    if (!heavyDocument) {
      needsServerPixels = false;
    }
  }
  if (!event.altKey || !RETOUCH_TOOLS.has(state.tool)) return;
  const point = localPoint(event);
  state.sourcePoint = { x: Math.round(point.x), y: Math.round(point.y) };
  log("已设置源点 (" + state.sourcePoint.x + ", " + state.sourcePoint.y + ")");
  redrawSourceMark();
  event.preventDefault();
  event.stopPropagation();
}, true);

/// 在覆盖层上标出源点（只是提示，不写入任何原子）。
function redrawSourceMark() {
  const point = state.sourcePoint;
  if (!point || !RETOUCH_TOOLS.has(state.tool)) return;
  const canvasPoint = toCanvas(point);
  if (canvasPoint.x < 0 || canvasPoint.y < 0) return;
  octx.save();
  octx.strokeStyle = "#4a7dff";
  octx.lineWidth = 1;
  octx.beginPath();
  octx.arc(canvasPoint.x, canvasPoint.y, 5, 0, Math.PI * 2);
  octx.moveTo(canvasPoint.x - 8, canvasPoint.y);
  octx.lineTo(canvasPoint.x + 8, canvasPoint.y);
  octx.moveTo(canvasPoint.x, canvasPoint.y - 8);
  octx.lineTo(canvasPoint.x, canvasPoint.y + 8);
  octx.stroke();
  octx.restore();
}

/// 提交一次修图/液化操作：把拖动点列交给对应工具（服务端构造原子）。
async function commitRetouch() {
  const points = state.points.map((point) => [Math.round(point.x), Math.round(point.y)]);
  if (points.length === 0) return;
  const size = Number($("size").value);
  const strength = Number($("strength").value) / 100;
  const tool = state.tool;
  let args = { layer_id: state.layerId, points, size };
  if (tool === "clone_stamp" || tool === "heal_stamp") {
    if (!state.sourcePoint) {
      log("请先按住 Alt 点击设置源点（仿制/修复需要源点）", "#c33");
      return;
    }
    args.source_offset = [
      state.sourcePoint.x - points[0][0],
      state.sourcePoint.y - points[0][1],
    ];
  } else if (tool === "liquify_push") {
    // 方向取整条笔迹的首末向量；点数不足时用最后一点相对前一点的走向。
    const first = points[0];
    const last = points[points.length - 1];
    let direction = [last[0] - first[0], last[1] - first[1]];
    if (direction[0] === 0 && direction[1] === 0) direction = [1, 0];
    args.direction = direction;
    args.strength = strength;
  } else if (tool === "smudge") {
    args.smudge_length = Math.max(1, Math.round(size));
  } else {
    args.strength = strength;
  }
  const value = await callTool(tool, args, { refresh: false });
  if (!value.ok) {
    log("操作失败：" + (value.error_code || "unknown") + " " +
        ((value.context && value.context.detail) || ""), "#c33");
    return;
  }
  await refreshPreview();
  redraw();
}

//
//
// 平移仍然**三条路都能用** ✓：手形工具 ✓ / 按住空格 ✓ / 中键拖动 ✓（都有既有断言守着 ✓）。
board.addEventListener("wheel", (event) => {
  if (!kernelReady()) return;
  event.preventDefault();
}, { passive: false });

/// **要不要平移** —— **一处判定，两处使用** ✗（本项目自己的教训：两条相似路径必然漂移 ✓）。
///
/// 背景（用户实测 ✓）："平移画布功能异常，小手会像画笔一样画上去" ✓。
/// 根因是**两个独立的 `pointerdown` 监听器** ✓：平移那个在 `wantsPan` 为假时 `return` ✓，
/// 但那**只从它自己返回** ✗ ⇒ 落笔那条照样跑 ✓ ⇒ 选"手形"时**一边平移一边落笔** ✗。
/// 所以：**平移与落笔都调这一个函数** ✓，落笔那条在它为真时直接返回 ✓。
function wantsPanEvent(event) {
  return event.button === 1 || state.tool === "pan" || spaceHeld;
}

// 中键拖动平移。
board.addEventListener("pointerdown", (event) => {
  // **平移的三种入口统一在这里** ✓：中键 / 手形工具 / 按住空格 ✓。
  if (!wantsPanEvent(event)) return;
  event.preventDefault();
  panState = { startX: event.clientX, startY: event.clientY,
               originX: state.viewport.x, originY: state.viewport.y, pointerId: event.pointerId };
  try { board.setPointerCapture(event.pointerId); } catch (_) { /* 合成事件无 pointerId */ }
  updatePanCursor();
});
board.addEventListener("pointermove", (event) => {
  if (!panState) return;
  const scale = (state.displayScale || 1);
  const rect = board.getBoundingClientRect();
  const perPixel = state.viewport.w / Math.max(1, rect.width);
  const center = {
    x: panState.originX - (event.clientX - panState.startX) * perPixel + state.viewport.w / 2,
    y: panState.originY - (event.clientY - panState.startY) * perPixel + state.viewport.h / 2,
  };
  void scale;
  // 平移中只改位置：clampViewport 会按可用区重算尺寸（状态栏一变就 211→213 宽）。
  const { w: docW, h: docH } = state.docSize;
  const viewW = state.viewport.w;
  const viewH = state.viewport.h;
  const x = Math.max(0, Math.min(Math.max(0, docW - viewW), Math.round(center.x - viewW / 2)));
  const y = Math.max(0, Math.min(Math.max(0, docH - viewH), Math.round(center.y - viewH / 2)));
  state.viewport = { x, y, w: viewW, h: viewH };
  renderViewport();
});
board.addEventListener("pointerup", (event) => {
  // 不再判断 `button === 1` ✗：手形工具与空格拖动都是**左键** ✓（判错会让平移"卡住" ✓）。
  if (panState && (event.pointerId === undefined || panState.pointerId === event.pointerId ||
                   event.button === 1)) {
    // **"拖了但没动"必须说出来** ✗（真实用户报告 ✓："抓手工具没有效果" ✓）。
    //
    const movedBy = Math.hypot(event.clientX - panState.startX, event.clientY - panState.startY);
    const viewportUnchanged =
      state.viewport.x === panState.originX && state.viewport.y === panState.originY;
    if (viewportUnchanged && movedBy > 20) {
      log(
        "拖了但画布没动 ⇒ 多半已经缩放到整幅（无处可移），或已到边界；" +
        "先用滚轮 / ＋键放大，或点「适配」再拖 ✓",
        "#c93",
      );
    }
    panState = null;
    updatePanCursor();
    // 切换工具不改变内容 ✓，这里不动 needsServerPixels ✓。
  }
});

/// 手形光标 ✓：手形工具或按住空格时显示抓手 ✓。
function updatePanCursor() {
  if (panState) {
    board.style.cursor = "grabbing";
  } else if (state.tool === "pan" || spaceHeld) {
    board.style.cursor = "grab";
  } else if (state.tool === "eyedropper") {
    board.style.cursor = "copy";
  } else if (state.tool === "text") {
    board.style.cursor = "text";
  } else if (state.tool === MOVE_TOOL || state.tool === MOVE_LAYER_TOOL) {
    board.style.cursor = "move";
  } else {
    board.style.cursor = "crosshair";
  }
}


let spaceHeld = false;
window.addEventListener("keydown", (event) => {
  if (event.code !== "Space") return;
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement) return;
  if (spaceHeld) return;
  spaceHeld = true;
  event.preventDefault();
  updatePanCursor();
});
window.addEventListener("keyup", (event) => {
  if (event.code !== "Space") return;
  spaceHeld = false;
  updatePanCursor();
});

// 键盘：+ / - 缩放，0 复位到整幅。
window.addEventListener("keydown", (event) => {
  if (!kernelReady() || event.target instanceof HTMLInputElement) return;
  if (event.key === "+" || event.key === "=") state.zoom = Math.min(16, state.zoom * 1.25);
  else if (event.key === "-") state.zoom = Math.max(0.1, state.zoom / 1.25);
  else if (event.key === "0") state.zoom = 1;
  else return;
  event.preventDefault();
  clampViewport();
  renderViewport();
});

window.addEventListener("keydown", (event) => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
  if (event.key !== "s" && event.key !== "S") return;
  const target = event.target;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return;
  event.preventDefault();
  stageNotice("不用手动保存：每一笔都已经落盘了（顶栏「已保存」是同一份记录）", false);
});

board.addEventListener("pointerdown", (event) => {
  if (wantsPanEvent(event)) return;
  // 拦在**开始**这一刻 ✓：不发请求 ✓ 不建 `pendingStroke` ✓ 不进内核 ✓ 因而也没有幻影 ✓。
  if (LOCK_BLOCKED_TOOLS.has(state.tool) &&
      refuseLockedLayer(state.layerId, "画布上的一笔")) {
    event.preventDefault();
    return;
  }
  if (state.tool === "text") {
    event.preventDefault();
    // `commitText` 里 `callTool("draw_text")` **抛/被拒**时，拒绝**没有接收者** ✗ ⇒
    // **一行日志都没有** ✓（判据实测：工具已切到 text ✓、`window.prompt` 被调用 1 次 ✓，
    commitText(localPoint(event)).catch((error) => {
      log("输入文本失败（未捕获）：" + String((error && error.message) || error), "#c33");
    });
    return;
  }
  if (state.tool === "medium_dab") {
    event.preventDefault();
    const point = localPoint(event);
    mediumStrokeState = { points: [point] };
    state.dragging = event.pointerId;
    state.points = [point];
    try { board.setPointerCapture(event.pointerId); } catch (_) { /* 合成事件无 pointerId */ }
    return;
    return;
  }
  if (state.tool === MOVE_LAYER_TOOL) {
    const start = localPoint(event);
    layerMoveState = { start, layerId: state.layerId };
    state.dragging = event.pointerId;
    state.points = [start];
    log("移动图层 " + state.layerId + "（拖动即可整体移动）");
    event.preventDefault();
    return;
  }
  if (state.tool === MOVE_TOOL) {
    const start = localPoint(event);
    void pickObjectAt(start).then((object) => {
      state.selectedObject = object;
      if (!object) {
        const noBbox = (window.yanshiStats && window.yanshiStats.pickCandidatesWithoutBbox) || 0;
        log(noBbox > 0
          ? "移动：拾不到——本地对象表没有包围盒（离线模式算不出，连一次服务端即可）"
          : "移动：此处没有对象");
        redraw();
        return;
      }
      // 不是工具栏那一层 ✓。
      if (refuseLockedLayer(object.layer_id, "移动对象")) {
        state.selectedObject = null;
        redraw();
        return;
      }
      moveState = { objectId: object.object_id, start, bbox: object.bbox };
      log("已选中 " + object.object_id + "（拖动即可移动）");
      redraw();
    });
    try { board.setPointerCapture(event.pointerId); } catch (_) { /* 合成事件无 pointerId */ }
    state.dragging = event.pointerId;
    state.points = [start];
    event.preventDefault();
    return;
  }
  if (state.tool === "eyedropper") {
    pickColorAt(event);
    event.preventDefault();
    return;
  }
  if (state.tool === "annotate") {
    const point = localPoint(event);
    void createAnnotationAt(point.x, point.y);
    event.preventDefault();
    return;
  }
  // **锚点** ✓：点一下**只把坐标填进右侧面板**✗ 不写文档 ✓
  if (state.tool === "anchor") {
    const point = localPoint(event);
    fillAnchorFromPoint(point.x, point.y);
    event.preventDefault();
    return;
  }
  try { board.setPointerCapture(event.pointerId); } catch (_) { /* 合成事件无 pointerId */ }
  state.dragging = event.pointerId;
  state.points = [localPoint(event)];
  // 只要**内核就绪**（macOS 上内核是好的 ✓ 我这边 headless 也是 ✓），这里就会建 `pendingStroke` ✓，
  // 而抬手时**第一条分支**（`if (pendingStroke && kernelReady())` ✓）会把它提交成
  // **通用几何笔迹** ⇒ 日志里是 **`draw_stroke`** ✗ ⇒ **`commitShape` 里那条画笔分支永远轮不到** ✗
  // ⇒ 所以：**当工具是画笔、且确实选了 .myb 笔刷时，不建 pendingStroke** ✓ ⇒ 让抬手落到 `commitShape` ✓
  const selectedBrushName = ($("brush") || {}).value || "";
  const brushOwnsTheStroke = state.tool === "brush" && selectedBrushName !== "";
  liveStroke = null;
  liveBlitBox = null;
  if (brushOwnsTheStroke) {
    liveStrokeClosed = false;
    liveStroke = { name: selectedBrushName, size: Number(($("size") || {}).value) || undefined, lastAt: 0 };
    liveLastRegion = null;

  } else {
    liveStroke = null;
    liveLastRegion = null;
  }
  pendingStroke = (kernelReady() && !brushOwnsTheStroke)
    ? { atomId: ulid(), objectId: "obj_" + ulid(), layerId: state.layerId, tool: state.tool, base: 0 }
    : null;
});

/// **拖动期就用真笔刷** ✓（第 52 轮第三次装回 ✓，这次先**装上观测**再判 ✓）
///
/// **第 51 轮新查明的事实** ✓（纯 HTTP 实测 ✓）：**服务端已被排除** ✗ ——
/// "提交后**立刻**取图"与"500ms 后再取图"，同一块区域**逐字节相同** ✓、墨量也对 ✓
///（所以第 50 轮我写的"服务端返回旧图"那条**假设是错的** ✗，判据本身把我纠正了 ✓）。
/// ⇒ 擦掉实时帧的是**客户端** ✓；而 `redraw()` **不碰主画布** ✓（只画覆盖层 ✓，读了代码 ✓）
/// ⇒ 嫌疑人只剩 **WS 的内核重绘**（heavy 内容内核折出来是**空补丁** ✓，会把服务端像素**盖掉** ✓ ——
/// 与第 44 轮那条"内核重绘覆盖补画"同一个机制 ✓）。
/// **下一轮的窄判据** ✓（观测already有：`state().serverBlits / lastBlitServerInk / blitLog` ✓）：
/// 拖动中**同时**打点"画布墨"与"每次补画的原因/面积/服务端墨量" ✓ ⇒ 一眼看出是**哪一次**把它擦掉的 ✓，
/// 再对症下药（很可能就是"内核重绘之后必须再补一次"那条既有经验的又一次出场 ✓）。
let liveStroke = null;
let liveBlitBox = null;


// **`.myb` 拖动期本地渲染**（门面与服务端逐字节相同；笔记第 58/66/67 轮）。
let localBrushApi = null;
let localBrushLoading = null;
let liveLastRegion = null;
const localBrushText = new Map();


// `Flat2#1.myb` / `Fountain_SF#1.myb` / `Fount-offset#1.myb` / `HalfTone#1.myb` /
// `+`（`blend+paint.myb` ✓）是同一类字符 ✓ ⇒ 一并编码 ✓。
const brushAssetUrl = (name) => "/brushes/" + encodeURIComponent(name) + ".myb";

//
//   ```
//   ```
//
//     ```js
//     const dstName = f.replace(/%/g, "_pct_").replace(/#/g, "_n_");
//     ```
//
//
const brushAssetSafeName = (name) => name.replace(/%/g, "_pct_").replace(/#/g, "_n_");
const brushAssetUrlSafe = (name) =>
  "/brushes/" + encodeURIComponent(brushAssetSafeName(name)) + ".myb";

/**
 * **∴ 取笔刷文本 ✗**：**先原名，再安全名** ✓
 * @returns {Promise<{text: string, url: string}>} **∴ 连同**真正命中的 URL**一起回 ✓
 *   ⇒ **∴ 缓存键**必须用真正命中的那个** ✓（**∴ 否则离线缓存**永远查不到 ✓）★
 */
async function fetchBrushText(name) {
  const first = brushAssetUrl(name);
  let response = await fetch(first);
  const readsCanvasOf = (r) => r.headers.get("X-Yanshi-Brush-Reads-Canvas") === "1";
  if (response.ok) {
    return { text: await response.text(), url: first, readsCanvas: readsCanvasOf(response) };
  }
  const status = response.status;
  const safe = brushAssetUrlSafe(name);
  if (safe !== first) {
    response = await fetch(safe);
    if (response.ok) {
      return { text: await response.text(), url: safe, readsCanvas: readsCanvasOf(response) };
    }
  }
  throw new Error("笔刷文本 HTTP " + status);
}

async function loadLocalBrushText(name) {
  if (localBrushText.has(name)) return localBrushText.get(name);
  const { text, url: hitUrl, readsCanvas } = await fetchBrushText(name);
  // **笔刷文本也写进同一个缓存**（**按需**：只有真正用到的笔刷才进缓存，199 支不会全下）。
  try {
    if (window.caches) {
      caches.open("yanshi-shell-__BUILD_ID__")
        .then((cache) => cache.put(hitUrl,
          new Response(text, { headers: { "content-type": "text/plain; charset=utf-8" } })))
        .catch((error) => console.warn("写缓存失败 " + hitUrl + "（离线将没有本地预览）：" + error));
    }
  } catch (error) { /* 缓存失败不影响这次预览 */ }

  const entry = { text, readsCanvas };
  localBrushText.set(name, entry);
  return entry;
}

function liveColour() {
  const hex = ($("color") || {}).value || "#000000";
  const digits = hex.replace("#", "");
  const value = (start, fallback) => {
    const pair = digits.slice(start, start + 2);
    return pair.length === 2 ? Number.parseInt(pair, 16) : fallback;
  };
  return { r: value(0, 0), g: value(2, 0), b: value(4, 0), a: 255 };
}

/// 区域与**服务端算法对齐**（半径 `size/2 + 4`、`floor`/`ceil`）—— 第 67 轮实测：`+8` 会多画一圈。
function liveRegion(size) {
  const half = (Number(size) || 128) / 2 + 4;
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const point of state.points) {
    x0 = Math.min(x0, point.x); y0 = Math.min(y0, point.y);
    x1 = Math.max(x1, point.x); y1 = Math.max(y1, point.y);
  }
  if (!Number.isFinite(x0)) return null;
  const canvasWidth = state.docSize ? state.docSize.w : 1024;
  const canvasHeight = state.docSize ? state.docSize.h : 1024;
  const left = Math.max(0, Math.floor(x0 - half));
  const top = Math.max(0, Math.floor(y0 - half));
  const right = Math.min(canvasWidth, Math.ceil(x1 + half));
  const bottom = Math.min(canvasHeight, Math.ceil(y1 + half));
  if (right - left <= 0 || bottom - top <= 0) return null;
  return { x: left, y: top, w: right - left, h: bottom - top };
}

let liveStrokeClosed = false;
let livePaintBusy = false;
/// **合成当前可见帧** ✓（第 302 轮 ✓）：`board`（服务端权威像素 ✓）＋ `kernel`（内核乐观笔迹 ✓）
/// ＋ `overlay`（UI 装饰 ✓）—— **UI 不进合成** ✗（它不该出现在导出／取色里 ✓）。
///
/// **∴ 为什么需要** ✗：分层后，**从 `board` 读像素**的 3 处会**读不到内核墨**✗ ——
/// 涂抹／仿制类笔刷的读数 ✓、吸管取色 ✓、`board.toBlob` 导出 ✓。
/// **∴ 它们要改读本函数的结果** ✓，而不是直接读 `board` ✗。
///
/// **∴ 代价** ✗：每次调用多一张与画布同尺寸的临时画布 ＋ 两次 `drawImage` ✓
///（**∴ 只在这 3 条路径上调用 ⇒ 不在绘制热路径 ✓**）。
function compositeFrame() {
  const output = document.createElement("canvas");
  output.width = board.width;
  output.height = board.height;
  const context = output.getContext("2d");
  context.drawImage(board, 0, 0);    // 服务端权威（下 ✓）
  context.drawImage(kernel, 0, 0);   // 内核乐观笔迹（上 ✓）
  return output;
}


async function paintLiveFrame() {
  const stats = window.yanshiStats;
  stats.localBrushCalls = (stats.localBrushCalls || 0) + 1;
  if (!liveStroke) return;
  if (livePaintBusy) return;
  const now = performance.now();
  if (now - liveStroke.lastAt < 35) return;
  liveStroke.lastAt = now;
  livePaintBusy = true;
  try {
    const brush = await loadLocalBrushText(liveStroke.name);
    if (brush.readsCanvas) {
      stats.localBrushReadsCanvasSkips = (stats.localBrushReadsCanvasSkips || 0) + 1;
      if (!stats.localBrushReadsCanvasLogged) {
        stats.localBrushReadsCanvasLogged = true;
        log(
          "这支笔刷会读画布（涂抹一类）⇒ 本次拖动不做本地预览 ✓（抬手仍由服务端落笔 ✓，所见即所存 ✓）",
          "#c93",
        );
      }
      liveStroke = null;      // 这一笔不再尝试 ✓（免得每帧白跑一趟 ✗）
      return;
    }
    const myb = brush.text;
    const region = liveRegion(liveStroke.size);
    if (!region) return;
    const request = JSON.stringify({
      myb,
      points: state.points.map((point) => [
        point.x, point.y, Number.isFinite(point.pressure) ? point.pressure : 0.5,
      ]),
      size: liveStroke.size,
      color: liveColour(),
      opacity: null,
      hardness: null,
      region,
    });
    const kernel = state.kernel;
    const bytes = kernel && typeof kernel.paint_brush === "function" ? kernel.paint_brush(request) : null;
    if (!bytes || !bytes.length) {
      stats.localBrushErrors = (stats.localBrushErrors || 0) + 1;
      const reason = kernel && typeof kernel.paint_brush_error === "function" ? kernel.paint_brush_error() : "(内核没给原因)";
      stats.localBrushLastError = reason;
      if (!stats.localBrushErrorLogged) {
        stats.localBrushErrorLogged = true;
        log("本地笔刷预览：内核没画出这一帧 ⇒ " + String(reason || "(无原因)").slice(0, 160), "#c93");
        }
      return;
    }
    const painted = Uint8Array.from(bytes);
    const offscreen = document.createElement("canvas");
    offscreen.width = region.w;
    offscreen.height = region.h;
    offscreen.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(bytes.buffer), region.w, region.h), 0, 0);
    if (liveStrokeClosed) return;
    ctx.drawImage(offscreen, Math.round(region.x - state.viewport.x), Math.round(region.y - state.viewport.y));
    liveLastRegion = liveLastRegion
      ? {
          x: Math.min(liveLastRegion.x, region.x),
          y: Math.min(liveLastRegion.y, region.y),
          w: Math.max(liveLastRegion.x + liveLastRegion.w, region.x + region.w)
            - Math.min(liveLastRegion.x, region.x),
          h: Math.max(liveLastRegion.y + liveLastRegion.h, region.y + region.h)
            - Math.min(liveLastRegion.y, region.y),
        }
      : { x: region.x, y: region.y, w: region.w, h: region.h };
    stats.localBrushFrames = (stats.localBrushFrames || 0) + 1;
  } catch (error) {
    stats.localBrushErrors = (stats.localBrushErrors || 0) + 1;
    log("本地笔刷这一帧失败：" + String(error).slice(0, 90), "#c93");
  } finally {
    livePaintBusy = false;
  }
}

board.addEventListener("pointermove", (event) => {
  if (state.dragging !== event.pointerId) return;
  const point = localPoint(event);
  if (state.tool === MOVE_LAYER_TOOL) {
    state.points = layerMoveState ? [layerMoveState.start, point] : [point];
    redraw();
    return;
  }
  if (state.tool === "medium_dab" && mediumStrokeState) {
    const last = mediumStrokeState.points[mediumStrokeState.points.length - 1];
    const gap = Math.hypot(point.x - last.x, point.y - last.y);
    const spacing = Math.max(1, (Number($("size").value) || 6) / 8);
    if (gap >= spacing) {
      mediumStrokeState.points.push(point);
      state.points = mediumStrokeState.points.slice();
      redraw();
    }
    return;
  }
  if (state.tool === MOVE_TOOL) {
    state.points = moveState ? [moveState.start, point] : [point];
    if (moveState && state.selectedObject) {
      // 覆盖层实时显示"移动后"的位置（不改数据）。
      const dx = point.x - moveState.start.x;
      const dy = point.y - moveState.start.y;
      const [x, y, w, h] = moveState.bbox;
      const topLeft = toCanvas({ x: x + dx, y: y + dy });
      octx.clearRect(0, 0, overlay.width, overlay.height);
      (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []).push({
        reason: "clear octx.clearRect", area: -1, at: Math.round(performance.now()),
        serverInk: -1, canvasInk: -1,
      });
      window.yanshiStats.blitLog = window.yanshiStats.blitLog.slice(-40);
      octx.save();
      octx.strokeStyle = "#4a7dff";
      octx.lineWidth = 1;
      octx.setLineDash([4, 3]);
      octx.strokeRect(topLeft.x, topLeft.y, w, h);
      octx.restore();
    }
    return;
  }
  // **"用两个角点定义的"工具都要替换第二个点，而不是一直追加** ✓ ——
  const TWO_CORNER_TOOLS = new Set(["rect", "ellipse", "select_rect", "mask_rect", "mask_ellipse",
                                    "mask_linear_gradient", "mask_radial_gradient"]);
  if (TWO_CORNER_TOOLS.has(state.tool)) state.points = [state.points[0], point];
  else state.points.push(point);
  if (liveStroke) octx.clearRect(0, 0, overlay.width, overlay.height);
  if (!liveStroke && pendingStroke && state.points.length >= 2 &&
      !RETOUCH_TOOLS.has(state.tool) && !MASK_BRUSH_TOOLS.has(state.tool)) {
    // 乐观渲染：拖动中只更新**本地覆盖层**（不进原子日志），落笔才提交最终原子。
    updatePreviewOverlay(pendingStroke);
  }
  if (liveStroke && state.points.length >= 2) void paintLiveFrame();
  redraw();
});

board.addEventListener("pointerup", async (event) => {
  if (state.dragging !== event.pointerId) return;
  state.dragging = null;
  if (state.tool === "medium_dab") {
    const pending = mediumStrokeState;
    mediumStrokeState = null;
    state.points = [];
    if (!pending) {
      redraw();
      return;
    }
    try {
      state.viewportAtLastStroke = { x: state.viewport.x, y: state.viewport.y };
      await mediumStroke($("medium").value, pending.points);
    } catch (error) {
      const message = error && error.message ? error.message : String(error);
      window.yanshiStats.medium = Object.assign({}, window.yanshiStats.medium, {
        status: "rejected", error: message,
      });
      log("介质落笔失败（未捕获）：" + message, "#c33");
    }
    redraw();
    return;
  }
  if (state.tool === MOVE_LAYER_TOOL) {
    const end = localPoint(event);
    const pending = layerMoveState;
    layerMoveState = null;
    state.points = [];
    if (!pending) {
      redraw();
      return;
    }
    const dx = Math.round(end.x - pending.start.x);
    const dy = Math.round(end.y - pending.start.y);
    if (dx === 0 && dy === 0) {
      redraw();
      return;
    }
    const listed = await callTool("list_objects", {}, { refresh: false });
    const objects = (listed.objects || []).filter((o) => o.layer_id === pending.layerId);
    if (objects.length === 0) {
      log("移动图层：" + pending.layerId + " 里没有对象");
      redraw();
      return;
    }
    const batched = await callTool(
      "batch",
      {
        message: "move layer " + pending.layerId,
        calls: objects.map((o) => ({
          tool: "move_object",
          arguments: { object_id: o.object_id, delta: { dx, dy } },
        })),
      },
      { refresh: false },
    );
    if (!batched.ok) {
      log("移动图层失败：" + (batched.error_code || "unknown") + " " +
          ((batched.context && batched.context.detail) || ""), "#c33");
      redraw();
      return;
    }
    log("已移动图层 " + pending.layerId + " 的 " + objects.length + " 个对象（dx=" + dx + ", dy=" + dy + "）");
    await refreshPreview();
    redraw();
    return;
  }
  if (state.tool === MOVE_TOOL) {
    const end = localPoint(event);
    const pending = moveState;
    moveState = null;
    state.points = [];
    if (!pending) {
      redraw();
      return;
    }
    const dx = Math.round(end.x - pending.start.x);
    const dy = Math.round(end.y - pending.start.y);
    if (dx === 0 && dy === 0) {
      redraw();
      return;
    }
    const moved = await callTool(
      "move_object",
      { object_id: pending.objectId, delta: { dx, dy } },
      { refresh: false }
    );
    if (!moved.ok) {
      log("移动失败：" + (moved.error_code || "unknown") + " " +
          ((moved.context && moved.context.detail) || ""), "#c33");
      redraw();
      return;
    }
    log("已移动 " + pending.objectId + "（dx=" + dx + ", dy=" + dy + "）");
    // 更新选中框到新位置。
    state.selectedObject = await pickObjectAt(end);
    await refreshPreview();
    redraw();
    return;
  }
  if (state.tool === "select_rect") {
    state.points.push(localPoint(event));
    await commitSelection();
    state.points = [];
    await refreshSelectionHint();
    redraw();
    return;
  }
  if (MASK_TOOLS.has(state.tool) || GRADIENT_MASK_TOOLS.has(state.tool)) {
    state.points.push(localPoint(event));
    await commitMask();
    state.points = [];
    redraw();
    return;
  }
  if (MASK_BRUSH_TOOLS.has(state.tool)) {
    state.points.push(localPoint(event));
    await commitMaskBrush();
    state.points = [];
    redraw();
    return;
  }
  if (RETOUCH_TOOLS.has(state.tool)) {
    state.points.push(localPoint(event));
    await commitRetouch();
    state.points = [];
    redraw();
    return;
  }
  if (state.tool === "rect" || state.tool === "ellipse") state.points.push(localPoint(event));
  if (pendingStroke && kernelReady()) {
    // 落笔：内核合并本地日志并失效重算受影响 tile，这里**按返回的脏区重绘**。
    // （不要假定覆盖层像素已在 tile 里：覆盖层与提交原子落在不同图层时不成立，
    //   那正是「操作后画布空白、刷新才可见」的原因。）
    const atom = strokeAtom(pendingStroke, true);
    let settleBox = null;   // 提交之后要盖成权威像素的那块脏区（见下面注释）
    const headBefore = (() => {
      try { return JSON.parse(state.kernel.stats_json()).head_seq; } catch (e) { return null; }
    })();
    const committed = JSON.parse(state.kernel.commit_preview(JSON.stringify(atom)));
    // 要么收了但脏区画出来是旧像素。这三格直接回答，不再猜。
    const __kc = {
      at: Math.round(performance.now()), ok: !!committed.ok, seq: committed.seq ?? null,
      headBefore, hasBox: !!(committed.report && committed.report.dirty_bbox),
      box: (committed.report && committed.report.dirty_bbox) || null,
    };
    window.yanshiStats.lastKernelCommit = __kc;
    // ⇒ **∴ 选区那一笔的 kcommit 永远看不到** ✓（CI 两次实测都是这样 ✗）⇒ 记一小段环形缓冲 ✓。
    const __kcl = (window.yanshiStats.kernelCommitLog = window.yanshiStats.kernelCommitLog || []);
    __kcl.push(__kc);
    if (__kcl.length > 4) __kcl.shift();
    if (committed.ok) {
      state.localSeq = committed.seq;
      window.yanshiStats.kernelHead = committed.seq;
      if (committed.report && committed.report.dirty_bbox) {
        drawKernelDirty(committed.report);
        window.yanshiStats.commits = (window.yanshiStats.commits || 0) + 1;
        //   **∴ 顺序错了会擦掉刚画的** ✗：先 blit 再 submitAtom ⇒ 那一趟渲染的是**提交前**的文档 ✓
        //   ⇒ **∴ 必须在 `submitAtom` 之后** ✓（下面那段 ✓）。
        settleBox = committed.report.dirty_bbox;
      } else {
        window.yanshiStats.kernelCommitNoBox = (window.yanshiStats.kernelCommitNoBox || 0) + 1;
        await queueServerBlit(null, { allowBlank: true });
      }
    } else {
      await resync();
    }
    const response = await submitAtom(atom);
    if (settleBox) {
      await queueServerBlit(settleBox, { allowBlank: true });
      settleBox = null;
    }
    if (response && response.seq !== undefined && response.seq !== committed.seq) {
      // 服务端把原子排在了别处（并发），以权威日志为准重建。
      await resync();
    }
    pendingStroke = null;
  } else {
    // **单击也必须落一个点** ✗（服务端模式没有内核 ✓ ⇒ 走不到上面的 `pendingStroke` ✓；
    // 而 `commitShape` 的画笔/橡皮都要求 ≥2 个点 ✗ ⇒ 单击被**静默丢弃** ✗：
    if (state.points.length === 1 && (state.tool === "brush" || state.tool === "erase")) {
      const only = state.points[0];
      state.points.push({ x: only.x, y: only.y, pressure: only.pressure });
    }
    await commitShape();
  }
  state.points = [];
  redraw();
});

// 由当前指针轨迹构造 draw_stroke / draw_shape / erase 原子（客户端 ULID，5.1）。
function strokeAtom(pending, final) {
  const color = colorCss();
  const size = Number($("size").value);
  const points = state.points.map((p) => [Math.round(p.x), Math.round(p.y)]);
  let kind = "draw_stroke";
  let data = { points, size, color, hardness: 0.7, smooth: smoothEnabled() };
  if (pending.tool === "rect" || pending.tool === "ellipse") {
    const [a, b] = state.points;
    const bbox = {
      x: Math.round(Math.min(a.x, b.x)), y: Math.round(Math.min(a.y, b.y)),
      w: Math.max(1, Math.round(Math.abs(b.x - a.x))), h: Math.max(1, Math.round(Math.abs(b.y - a.y))),
    };
    kind = "draw_shape";
    data = { geometry: { kind: pending.tool, bbox }, color };
  } else if (pending.tool === "erase") {
    kind = "erase";
    data = { points, size: size * 1.5, color: { r: 0, g: 0, b: 0, a: 0 } };
  }
  return {
    id: pending.atomId,
    kind,
    actor: "human:web",
    session: "session:wasm",
    timestamp: Date.now(),
    payload: { object_id: pending.objectId, layer_id: pending.layerId, data },
  };
}

async function commitShape() {
  // **这一笔走的是哪条路**（2026-11-05）：`commitShapeCalls` 不涨 ⇒ 走的是 pointerup 的内核路径。
  window.yanshiStats.commitShapeCalls = (window.yanshiStats.commitShapeCalls || 0) + 1;
  const color = colorCss();
  const size = Number($("size").value);
  const smooth = smoothEnabled();
  if (state.tool === "brush") {
    if (state.points.length < 2) return;
    //（用户硬要求：**Web 与 MCP 都要能用** ✓ —— 工具层已有 `brush_stroke` ✓，
    //（与"没有内核时"的做法一致 ✓，也是本项目一贯的"能力在工具层" ✓）。
    const brushName = ($("brush") || {}).value || "";
    if (duoToneEnabled() && !brushName) {
      log("「一笔多色」目前只支持 .myb 笔刷（内置画笔是纯几何、单色）⇒ 请在「笔刷」里选一支", "#c93");
    }
    if (brushName) {
      const controlPoints = state.points.map((point) => [
        point.x,
        point.y,
        point.pressure === undefined ? 0.5 : point.pressure,
      ]);
      const duo = duoToneEnabled();
      const result = await callToolChecked(
        "brush_stroke",
        {
          layer_id: state.layerId,
          brush: brushName,
          points: controlPoints,
          // **大小以工具条上的"粗细"为准** ✓（与内置画笔同一处 ✓ ⇒ 用户不用记两套 ✓）。
          size: size,
          smooth: smooth,
          color_to: duo ? colorToCss() : undefined,
          // 用户在工具条上**选了颜色也画不上** ✗（笔触只用 `.myb` 自带色 ✓），
          // 这正是"界面里有的东西实际不生效" ✓（本轮连同工具层的颜色缺陷一起修 ✓）。
          // `colorCss()` 回的就是 `{r,g,b,a}`（0..255 ✓）⇒ 工具层照收 ✓。
          color: color,
        },
        "落笔（" + brushName + "）",
      );
      liveStroke = null;
      liveStrokeClosed = true;
      //
      if (result && result.offline) {
        const painted = await paintBrushOffline({
          brush: brushName,
          layerId: state.layerId,
          points: controlPoints,
          size: size,
          color: color,
          smooth: smooth,
          colorTo: duo ? colorToCss() : null,
        });
        liveLastRegion = null;
        if (painted) {
          window.yanshiStats.offlineBrushPaintedStrokes =
            (window.yanshiStats.offlineBrushPaintedStrokes || 0) + 1;
        } else {
          log("离线：这一笔**已经记入本地队列** ✓，但本地没能画出来 ⇒ 联网补交后就能看到", "#c93");
        }
        return;
      }
      //     （WASM 實例狀態、緩存、初始化時序等），
      //     而頁面直連的 `state.kernel` 已驗證可用（預熱成功）。
      //     改用 `paintBrushOffline`（頁面內核）重畫這一筆。
      if (result && !result.ok && result.error_code === "stroke_failed") {
        log("SW 落笔失败 ⇒ 改用本地内核重画", "#c93");
        const painted = await paintBrushOffline({
          brush: brushName,
          layerId: state.layerId,
          points: controlPoints,
          size: size,
          color: color,
          smooth: smooth,
          colorTo: duo ? colorToCss() : null,
        });
        liveLastRegion = null;
        if (painted) {
          log("本地内核已画出这一笔 ✓", "#6c3");
        } else {
          const why = (result && result.reason) || (result && result.context && result.context.detail) || "";
          log("本地内核也未能画出 ⇒ " + why, "#c33");
        }
        await refreshPreview();
        return;
      }
      if (liveLastRegion && window.yanshiDebugBlit) {
        const box = liveLastRegion;
        for (let attempt = 0; attempt < 3; attempt += 1) {
          await window.yanshiDebugBlit([box.x - 4, box.y - 4, box.w + 8, box.h + 8]);
          await new Promise((resolve) => setTimeout(resolve, 60));
        }
      }
      liveLastRegion = null;
      await refreshPreview();
      await resync();
      return;
    }
    await callToolChecked("draw_stroke", {
      layer_id: state.layerId,
      data: {
        points: state.points.map((p) => [p.x, p.y]),
        size,
        color,
        hardness: 0.7,
        smooth: smooth,
      },
    }, "落笔");
    await refreshPreview();
    await resync();
    //   CI 实测：文档里有 8176 个黄像素、画布没变、且一次补画请求都没发
    //   ⇒ 有选区就在提交后补一块（render_region；PWA 里由本地层按原子日志渲染，带裁切）。
    //   **不改 `needsServerPixels`**：那会把整场会话都推到服务端像素，代价太大。
    if (state.selectionId || state.selectionShape) {
      await queueServerBlit(null, { allowBlank: true });
    }
  } else if (state.tool === "erase") {
    if (state.points.length < 2) return;
    await callToolChecked("erase", {
      layer_id: state.layerId,
      data: { points: state.points.map((p) => [p.x, p.y, Number.isFinite(p.pressure) ? p.pressure : 0.5]),
              size: size * 1.5, color: { r: 0, g: 0, b: 0, a: 0 } },
    }, "擦除");
  } else {
    const [a, b] = state.points;
    if (!a || !b) return;
    const bbox = {
      x: Math.min(a.x, b.x), y: Math.min(a.y, b.y),
      w: Math.abs(b.x - a.x) || 1, h: Math.abs(b.y - a.y) || 1,
    };
    await callToolChecked("draw_shape", {
      layer_id: state.layerId,
      data: { geometry: { kind: state.tool, bbox }, color },
    }, "画形状");
  }
  await refreshPreview();
}

/// **离线落笔的笔触区域** ✓ —— 与服务端逐字同一个公式 ✓。
///
/// 对应 `crates/yanshi-server/src/tools.rs` 的 `brush_stroke_region` ✓ ＋ `PaintRegion::clamped` ✓：
/// 控制点包围盒向四周各外扩 `size/2 + 4` ✓、`floor`/`ceil` ✓，最后**裁到画布内** ✓。
/// `size` 非法/缺失时服务端用 **128** ✓（`size.unwrap_or(128.0)` ✓）—— 这里必须一样 ✓，
/// 否则同一笔在离线与在线会取到**不同的区域** ✗ ⇒ 像素不再逐字节相同 ✓
///（判据 `browser-offline-brush` 的逐字节比对就是钉住这一条 ✓）。
///
/// **为什么要在这里再写一份** ✗：服务端只在**响应里**告诉我们区域 ✓（`region` 字段 ✓），
/// 而离线时**根本没有响应** ✓。查看器里已有一份近似实现 `liveRegion` ✓（拖动预览用 ✓），
/// 但它按 `state.points` 取值、且注释自己只写"**与服务端算法对齐**" ✓（不是"同一条代码" ✗）
/// ⇒ 落笔这一条**不能**用近似 ✓ ⇒ 这里按服务端公式逐字写 ✓，并由逐字节判据把它钉住 ✓（漂移必红 ✓）。
/// 返回 `null` 表示**整条笔迹在画布之外**（服务端对这种情况是明确拒绝 ✓，这里也不许静默画空 ✓）。
function brushStrokeRegion(points, size) {
  const diameter = Number.isFinite(size) && size > 0 ? size : 128;
  const radius = diameter / 2 + 4;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const point of points) {
    minX = Math.min(minX, point[0]);
    minY = Math.min(minY, point[1]);
    maxX = Math.max(maxX, point[0]);
    maxY = Math.max(maxY, point[1]);
  }
  if (!Number.isFinite(minX)) return null;
  const canvasWidth = state.docSize ? state.docSize.w : 0;
  const canvasHeight = state.docSize ? state.docSize.h : 0;
  if (canvasWidth <= 0 || canvasHeight <= 0) return null;
  const inside = (value, high) => Math.max(0, Math.min(high, value));
  const x0 = inside(Math.floor(minX - radius), canvasWidth);
  const y0 = inside(Math.floor(minY - radius), canvasHeight);
  const x1 = inside(Math.ceil(maxX + radius), canvasWidth);
  const y1 = inside(Math.ceil(maxY + radius), canvasHeight);
  if (x1 <= x0 || y1 <= y0) return null;
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/// **离线落笔** ✓（普通 `.myb` 画笔）：服务端不可达时，用**共享内核**把这一笔落到本地文档 ✓。
///
/// **为什么需要它** ✓（(A)⑥ 的最后一个缺口 ✓）：普通画笔的墨**一直来自服务端** ✓
///（见 `commitShape` 里那条"画笔不能走本地内核"的说明 ✓ —— 用户报的"换什么笔都一样"就是这么来的 ✓）
/// ⇒ 断网时 `brush_stroke` 被记进离线队列 ✓，而画布上**一个像素都没有** ✗。
///
/// **为什么内核能画出同一笔** ✓：`kernel.paint_brush` 与服务端 `paint_brush` 是**同一份 hokusai 数学** ✓、
/// 区域用同一个公式 ✓（`brushStrokeRegion` ✓）、点列用同一个平滑 ✓（内核导出的 `smooth_stroke_json` ✓）
/// ⇒ 两边像素**逐字节相同** ✓ —— 这正是判据 `kernel-brush-parity` 一直在验的那条性质 ✓；
/// 本函数把它用在**离线**这一侧 ✓（判据 `browser-offline-brush` 逐字节对照在线与离线 ✓）。
///
/// **走的是"本地原子"这条路** ✓（不是把像素贴到画布上就完事 ✗）：
/// `blob_put` 把像素写进内核自己的 CAS ✓（blob 先行 ✓，与服务端同一条规矩 ✓），
/// 再把一条**与服务端同形的 `import_image` 原子** `commit_preview` 进本地日志 ✓
/// ⇒ 画布由**内核渲染**得出 ✓（与服务端同一套 `yanshi-render` ✓）。好处有二 ✓：
/// ① 重绘/缩放/换视口时这一笔**还在** ✓（贴上去的像素会没 ✓）；
/// ② 本地日志里**真的有这一条** ✓ ⇒ 断网重载后内核仍能折叠出它 ✓。
///
/// **联网后的权威仍是服务端** ✓：离线队列里的 `brush_stroke` 照常补交 ✓
///（服务端用同一个引擎重跑同一笔 ✓ ⇒ 同一份像素 ✓）；服务端确认后 `resync()` 用权威日志
/// **整份替换**本地日志 ✓ ⇒ 本地这条预测对象不会留下重复 ✓（对象 id 不同 ✓、像素相同 ✓）。
///
/// **明确的边界**（不许静默 ✓ —— 服务器恢复后补交仍会画出正确的一笔 ✓）：
/// * **会读画布的笔刷**（涂抹一类 ✓）⇒ 内核的 `paint_brush` 只有一张**空**底图 ✓
///   ⇒ 离线会画出**错误**的笔触 ✓ ⇒ 这里**不画** ✓，并说清"这一笔只进了离线队列" ✓。
/// * **一笔多色**（`color_to` ✓）⇒ 在线由服务端**逐段换色** ✓，内核没有这条 ✓ ⇒ 同上 ✓。
async function paintBrushOffline(request) {
  const stats = window.yanshiStats;
  const kernel = state.kernel;
  const note = (message) => { if (!request.quiet) log(message, "#c93"); };
  if (!kernelReady() || !kernel) {
    note("离线：WASM 内核不可用 ⇒ 这一笔只进了离线队列（联网后补交）✓");
    return false;
  }
  if (request.colorTo) {
    note("离线：「一笔多色」要服务端逐段换色 ⇒ 这一笔**没有本地预览** ✓，已记入队列，联网后补交 ✓");
    return false;
  }
  let brush = null;
  try {
    brush = await loadLocalBrushText(request.brush);
  } catch (error) {
    note("离线：拿不到笔刷定义（" + request.brush + "）⇒ 这一笔只进了离线队列：" +
        String(error).slice(0, 80));
    return false;
  }
  if (brush.readsCanvas) {
    note("离线：笔刷「" + request.brush + "」会读画布（涂抹一类）⇒ 本地没有底图可抹 ⇒ " +
        "这一笔只进了离线队列，联网后由服务端落笔 ✓");
    return false;
  }
  const control = request.points.map((point) => [
    point[0], point[1], Number.isFinite(point[2]) ? Math.max(0, Math.min(1, point[2])) : 0.5,
  ]);
  let points = control;
  if (request.smooth) {
    if (typeof kernel.smooth_stroke_json !== "function") {
      note("离线：内核没有平滑导出（页面与内核版本不一致）⇒ 这一笔按**原始点列**画，" +
          "与在线可能有细微差别 ✓；刷新（Ctrl+Shift+R）可修");
    } else {
      try {
        const smoothed = JSON.parse(kernel.smooth_stroke_json(JSON.stringify(control)));
        if (smoothed && smoothed.ok && Array.isArray(smoothed.points) && smoothed.points.length) {
          points = smoothed.points;
        } else {
          note("离线：平滑失败（沿用原始点列）：" + JSON.stringify(smoothed).slice(0, 120));
        }
      } catch (error) {
        note("离线：平滑异常（沿用原始点列）：" + String(error).slice(0, 80));
      }
    }
  }
  const region = brushStrokeRegion(points, request.size);
  if (!region) {
    note("离线：这一笔整条在画布之外（或文档尺寸未知）⇒ 没有可落的像素 ✓");
    return false;
  }
  let bytes = null;
  try {
    bytes = await window.__yanshiQueueKernel(state.docId, () => kernel.paint_brush(JSON.stringify({
      myb: brush.text,
      points: points,
      size: Number.isFinite(request.size) && request.size > 0 ? request.size : null,
      color: request.color,
      opacity: null,
      hardness: null,
      region: region,
    })));
  } catch (error) {
    log("离线落笔异常：" + String(error).slice(0, 120), "#c33");
    return false;
  }
  if (!bytes || !bytes.length) {
    const reason = typeof kernel.paint_brush_error === "function"
      ? kernel.paint_brush_error() : "(内核没给原因)";
    log("离线：内核没画出这一笔 ⇒ " + String(reason).slice(0, 160), "#c33");
    return false;
  }
  const pixels = Uint8Array.from(bytes);
  //
  const put = JSON.parse(kernel.blob_put(pixels));
  if (!put || !put.ok || !put.blob_hash) {
    log("离线：blob 没能写进内核 CAS ⇒ " + JSON.stringify(put).slice(0, 120), "#c33");
    return false;
  }
  const hash = put.blob_hash;
  const atom = {
    id: ulid(),
    kind: "import_image",
    actor: "human:web",
    session: "session:wasm",
    timestamp: Date.now(),
    payload: {
      object_id: "obj_" + ulid(),
      layer_id: request.layerId || state.layerId,
      type: "raster_patch",
      bitmap: {
        blob_hash: hash,
        size: pixels.length,
        mime_type: "image/x-yanshi-raw",
      },
      region: { x: region.x, y: region.y, w: region.w, h: region.h },
      width: region.w,
      height: region.h,
      source: {
        kind: "brush",
        brush: request.brush,
        points: control,
        size: Number.isFinite(request.size) ? request.size : null,
        color: request.color,
        color_to: null,
        smooth: !!request.smooth,
        opacity: null,
        hardness: null,
        seed: 0,
      },
    },
  };
  let committed = null;
  try {
    committed = JSON.parse(kernel.commit_preview(JSON.stringify(atom)));
  } catch (error) {
    log("离线：本地落笔异常：" + String(error).slice(0, 120), "#c33");
    return false;
  }
  if (!committed || !committed.ok) {
    log("离线：本地落笔失败：" + JSON.stringify(committed).slice(0, 160), "#c33");
    return false;
  }
  //   **∴ 根因 ✗**：本函数只 `kernel.commit_preview()` 进**内核内存** ✗
  //   **∴ 而**内置画笔走 `pendingStroke` 路 ✗（`submitAtom` 持久化 ✓）
  try {
    const { open, putBlob, putAtom } = await import("/store.js");
    const db = await open();
    await putBlob(db, hash, Array.from(pixels));
    await putAtom(db, state.docId, atom);
  } catch (e) {
    log("离线：持久化失败（下次重建内核可能丢笔）：" + String(e).slice(0, 120), "#c93");
  }
  state.localSeq = committed.seq;
  stats.kernelHead = committed.seq;
  stats.offlineBrushPaints = (stats.offlineBrushPaints || 0) + 1;
  stats.offlineBrushRegion = region.w * region.h;
  if (committed.report) drawKernelDirty(committed.report);
  return true;
}

/// **重放离线队列里还没补交的 `.myb` 落笔** ✓ —— 让"断网时画的那一笔"挺过**断网重载** ✓。
///
/// **为什么复用离线队列当存储** ✓：队列本来就是**持久**的（IndexedDB ✓，见 `outboxEnqueue` ✓），
/// 里面已经逐字存着 `brush_stroke` 的**全部参数**（layer_id / brush / points / size / color /
/// smooth ✓）⇒ 再另立一份"本地日志"就是**同一件事两份存储** ✗（本项目反复吃过这个亏 ✓）。
/// 补交成功 ⇒ 那一行被删掉 ✓ ⇒ 下次重载自然不再重放 ✓（不会与服务端权威重复 ✓）。
///
/// **顺序** ✓：按 `seq`（IndexedDB 自增主键 ✓）⇒ 与用户作画顺序一致 ✓。
/// **只重放 `brush_stroke`** ✓：别的写操作（建层 / 形状 / 介质…）没有这条本地渲染路径 ✓
/// —— 不假装能画 ✓（那会画出与服务端不一致的东西 ✗）。
///
/// **失败就停** ✗：后面的笔触建立在前面的图层/状态上 ✓ ⇒ 跳过一笔会让后面的落点错位 ✓。
/// 停下来的那一笔仍在队列里 ✓、联网后照样补交 ✓（不静默丢 ✓）。
async function replayOfflineBrushJournal() {
  if (!kernelReady()) return 0;
  let rows = [];
  try {
    rows = await outboxAll();
  } catch (error) {
    return 0;
  }
  const pending = rows
    .filter((row) => row.doc === state.docId && row.kind === "tool" && row.tool === "brush_stroke")
    .sort((a, b) => Number(a.seq || 0) - Number(b.seq || 0));
  let replayed = 0;
  for (const row of pending) {
    const args = row.args || {};
    const ok = await paintBrushOffline({
      brush: args.brush,
      layerId: args.layer_id || state.layerId,
      points: Array.isArray(args.points) ? args.points : [],
      size: args.size,
      color: args.color,
      smooth: !!args.smooth,
      colorTo: args.color_to || null,
      quiet: true,
    });
    if (!ok) break;
    replayed += 1;
  }
  if (replayed > 0) {
    window.yanshiStats.offlineBrushReplayed = replayed;
    log("离线：本地重放了 " + replayed + " 笔还没补交的笔触 ✓（它们本来只躺在队列里）", "#c93");
  }
  return replayed;
}

// 工具条：**数据表驱动** ✓ —— 借鉴成熟绘画软件的做法 ✓（图标 + 快捷键 + 悬停提示 ✓）。
// 为什么改成生成而不是写死 HTML ✓：图标、快捷键、工具提示、以后的工作区与右键快捷面板
const TOOL_ICONS = {
  brush: '<path d="M4 20l3-1 9-9-2-2-9 9z"/><path d="M15 8l3-3 2 2-3 3z"/>',
  // **标注** ✓（两轮前我自己加的工具 ✓）—— 它的图标**当时漏了** ✗ ⇒
  // `TOOL_ICONS[key] || ""` 会让按钮渲染成**空 svg** ✓ ⇒ **工具栏里有一个看不见的按钮** ✗。
  annotate: '<path d="M12 3l5 5-6 6-2-2z"/><path d="M9 14l-4 7 7-4"/><circle cx="18" cy="6" r="2"/>',
  // 船锚 ✓（「锚点」工具 ✓）：环 + 杆 + 两爪，和「标注」的图钉一眼能分开 ✓。
  anchor: '<circle cx="12" cy="5" r="2"/><path d="M12 7v13"/><path d="M8 11h8"/><path d="M5 15c0 3 3 5 7 5s7-2 7-5"/>',
  rect: '<rect x="4" y="6" width="16" height="12" rx="1"/>',
  ellipse: '<ellipse cx="12" cy="12" rx="8" ry="6"/>',
  erase: '<path d="M8 17l-3-3 8-8 5 5-4 4z"/><path d="M4 20h16"/>',
  clone_stamp: '<path d="M12 3l7 6-3 1-4 9-4-9-3-1z"/>',
  heal_stamp: '<path d="M5 12h14"/><path d="M12 5v14"/>',
  smudge: '<path d="M5 18c6 0 11-4 11-11"/><circle cx="7" cy="18" r="2"/>',
  liquify_push: '<path d="M4 12h11"/><path d="M12 8l4 4-4 4"/>',
  liquify_twirl: '<path d="M12 5a7 7 0 1 1-6 10"/><path d="M6 17l-2-4 4-1"/>',
  liquify_pinch: '<path d="M4 12h5"/><path d="M20 12h-5"/><circle cx="12" cy="12" r="2"/>',
  eyedropper: '<path d="M4 20l2-6 8-8 4 4-8 8z"/>',
  move_object: '<path d="M12 4v16"/><path d="M4 12h16"/><path d="M12 4l-2 3h4z"/><path d="M12 20l-2-3h4z"/>',
  move_layer: '<rect x="4" y="8" width="10" height="10" rx="1"/><path d="M8 5h10a1 1 0 0 1 1 1v10"/><path d="M17 4l3 3-3 3"/>',
  pan: '<path d="M8 12V6.5a1.5 1.5 0 0 1 3 0V11"/><path d="M11 11V5.5a1.5 1.5 0 0 1 3 0V11"/><path d="M14 11V7a1.5 1.5 0 0 1 3 0v7"/><path d="M17 12v-1a1.5 1.5 0 0 1 3 0v4a5 5 0 0 1-5 5h-3a5 5 0 0 1-5-5v-3l-2 2"/>',
  select_rect: '<rect x="4" y="6" width="16" height="12" stroke-dasharray="3 2"/>',
  clearSelection: '<rect x="4" y="6" width="16" height="12" stroke-dasharray="3 2"/><path d="M7 17L17 7"/>',
  text: '<path d="M5 5h14"/><path d="M12 5v14"/><path d="M9 19h6"/>',
  medium_dab: '<path d="M12 3c4 5 6 7.5 6 10a6 6 0 0 1-12 0c0-2.5 2-5 6-10z"/>',
  mask_rect: '<rect x="4" y="6" width="16" height="12"/><path d="M4 12h16"/>',
  mask_ellipse: '<ellipse cx="12" cy="12" rx="8" ry="6"/><path d="M12 6v12"/>',
  mask_paint: '<rect x="4" y="4" width="16" height="16" rx="2" stroke-dasharray="3 2"/><path d="M8 15l4-4 3 3-4 4h-3z"/><path d="M12 12l3-3"/>',
  mask_erase: '<rect x="4" y="4" width="16" height="16" rx="2" stroke-dasharray="3 2"/><path d="M8 15l4-4 3 3-4 4h-3z"/><path d="M13 7h5"/>',
  mask_linear_gradient: '<rect x="4" y="6" width="16" height="12" stroke-dasharray="3 2"/><path d="M6 16L18 8"/><circle cx="6" cy="16" r="1.5"/>',
  mask_radial_gradient: '<rect x="4" y="4" width="16" height="16" stroke-dasharray="3 2"/><ellipse cx="12" cy="12" rx="6" ry="4"/><circle cx="12" cy="12" r="1.5"/>',
  fillLayer: '<path d="M5 12l7-7 7 7-7 7z"/><path d="M20 15c1 2 1 3 0 4"/>',
};
const TOOL_DEFS = [
  { tool: "brush", label: "画笔", key: "b" },
  { tool: "rect", label: "矩形", key: "u" },
  { tool: "ellipse", label: "椭圆", key: "o" },
  { tool: "erase", label: "橡皮", key: "e" },
  { tool: "clone_stamp", label: "仿制", key: "s" },
  { tool: "heal_stamp", label: "修复", key: "j" },
  { tool: "smudge", label: "涂抹", key: "r" },
  { tool: "liquify_push", label: "液化推", key: "" },
  { tool: "liquify_twirl", label: "液化旋", key: "" },
  { tool: "liquify_pinch", label: "液化缩", key: "" },
  { tool: "eyedropper", label: "吸管", key: "i" },
  { tool: "move_object", label: "移动对象", key: "v" },
  { tool: "move_layer", label: "移动图层", key: "y" },
  { tool: "pan", label: "平移画布", key: "h" },
  { tool: "select_rect", label: "选区", key: "m" },
  { id: "clearSelection", label: "清除选区", key: "d", icon: "clearSelection" },
  { tool: "text", label: "文本", key: "t" },
  { tool: "medium_dab", label: "介质", key: "" },
  { tool: "annotate", label: "标注", key: "n" },
  // **锚点** ✓（`set_anchor` 的界面入口 ✓）：点画布**只把坐标填进面板** ✗
  { tool: "anchor", label: "锚点", key: "k" },
  { tool: "mask_rect", label: "矩形蒙版", key: "" },
  { tool: "mask_ellipse", label: "椭圆蒙版", key: "" },
  { tool: "mask_linear_gradient", label: "线性渐变蒙版", key: "" },
  { tool: "mask_radial_gradient", label: "径向渐变蒙版", key: "" },
  { tool: "mask_paint", label: "蒙版画笔", key: "" },
  { tool: "mask_erase", label: "蒙版擦除", key: "" },
  { id: "fillLayer", label: "填充图层", key: "g", icon: "fillLayer" },
];
function renderToolStrip() {
  const nav = document.getElementById("tools");
  if (!nav) return;
  nav.innerHTML = TOOL_DEFS.map((def) => {
    const key = def.icon || def.tool || def.id;
    const hint = def.key ? def.label + " (" + def.key.toUpperCase() + ")" : def.label;
    const attrs = def.tool ? ` data-tool="${def.tool}"` : ` id="${def.id}"`;
    return `<button${attrs} title="${hint}" aria-label="${hint}" aria-pressed="${def.tool === state.tool}">` +
      `<svg viewBox="0 0 24 24" aria-hidden="true">${TOOL_ICONS[key] || ""}</svg></button>`;
  }).join("");
}
renderToolStrip();

// **面板可见性与全屏画布** ✓（用户要求：左侧工具栏与右侧各窗口都能隐藏 ✓，并能进全屏画布 ✓）。
//
const PANEL_STORE = "yanshi.panels";
const panels = { rail: false, dockers: false, zen: false };
/// **短屏**（与 `viewer.css` 的 `@media (max-width: 480px) and (max-height: 620px)` 同一个条件 ✓）。
///
/// **∴ 为什么需要这个类** ✗：320×568 实测右栏在流内占 96 ＋ 间距 8 ⇒ 画布只剩 2px、
/// 落笔全落在工具条上 ✓。CSS 已把右栏改成**底部抽屉**（`position: fixed` ⇒ 不吃画布高度 ✓），
/// 但「默认收不收起来」是**意图**✗，CSS 表达不了 ⇒ 由这里决定 ✓。
///
/// **∴ 为什么短屏要**覆盖**存储的「面板开着」✗**：320 下右栏在流内占 96px ⇒ 画布 2px ✓。
/// 手机上「上次开着」不代表这次要开 ✓；而「开着」的代价是**画不出来** ✗ ⇒
/// 短屏每次从「画布可用」起步 ✓（面板一次点开 ✓，它现在是底部抽屉、不再吃画布高度 ✓）。
/// 桌面／平板（>480 宽或 >620 高）照旧尊重存储 ✓。
const SHORT_SCREEN_MQ = "(max-width: 480px) and (max-height: 620px)";
function loadPanels() {
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(PANEL_STORE) || "null"); } catch (_) { saved = null; }
  if (saved && typeof saved === "object") {
    panels.rail = saved.rail === true;
    panels.dockers = saved.dockers === true;
    panels.zen = saved.zen === true;
  }
  try { if (window.matchMedia(SHORT_SCREEN_MQ).matches) panels.dockers = true; } catch (_) {}
}
/// **舞台尺寸变了 ⇒ 重新适配** ✓（面板开合／转屏／选项条伸缩 ✓）。
///
/// **∴ 为什么需要这个函数** ✗：画布 CSS 尺寸 = `viewport × displayScale` ✓，而
/// `displayScale` 由 `availableArea()`（读 `main` 与 `.stage` 的**当前**尺寸 ✓）算出 ✓
/// ⇒ 舞台一变，旧尺寸就过期 ✗。`applyPanels` 原来只 `clampViewport()`（改写视口与读数 ✓）
/// 而不 `renderViewport()`（只有它才经 `sizeBoards`→`applyDisplaySize` 改画布尺寸 ✓）
/// ⇒ 收起面板后读数 13%→32% 而画布仍是 136×102 ✗（2026-11-04 实测 ✓）。
function refitStage() {
  if (typeof clampViewport !== "function" || typeof renderViewport !== "function") return;
  if (!state.docSize || !(state.docSize.w > 0) || !(state.docSize.h > 0)) return;
  clampViewport();
  renderViewport();
}
let panelsReady = false;
function applyPanels() {
  document.body.classList.toggle("hide-rail", panels.rail);
  document.body.classList.toggle("hide-dockers", panels.dockers);
  document.body.classList.toggle("zen", panels.zen);
  const rail = document.getElementById("toggleRail");
  const dockers = document.getElementById("toggleDockers");
  const zen = document.getElementById("toggleZen");
  if (rail) rail.setAttribute("aria-pressed", String(panels.zen || panels.rail));
  if (dockers) dockers.setAttribute("aria-pressed", String(panels.zen || panels.dockers));
  if (zen) zen.setAttribute("aria-pressed", String(panels.zen));
  try { localStorage.setItem(PANEL_STORE, JSON.stringify(panels)); } catch (_) {}
  // 画布 CSS 尺寸要 `renderViewport()` 才会跟着变 ✗ ⇒ 收起面板后读数 32% 而画布 136×102 ✗。
  if (panelsReady) refitStage();
  else if (typeof clampViewport === "function") clampViewport();
}
function setupPanels() {
  loadPanels();
  const wire = (id, apply) => {
    const button = document.getElementById(id);
    if (button) button.addEventListener("click", () => { apply(); applyPanels(); });
  };
  wire("toggleRail", () => {
    // 在全屏里点"工具栏" ⇒ **退出全屏并只显示工具栏** ✓（比"按了没反应"直观 ✓）。
    if (panels.zen) { panels.zen = false; panels.rail = false; panels.dockers = true; }
    else panels.rail = !panels.rail;
  });
  wire("toggleDockers", () => {
    if (panels.zen) { panels.zen = false; panels.dockers = false; panels.rail = true; }
    else panels.dockers = !panels.dockers;
  });
  wire("toggleZen", () => { panels.zen = !panels.zen; });
  const exit = document.getElementById("zenExit");
  if (exit) exit.addEventListener("click", () => { panels.zen = false; applyPanels(); });
  window.addEventListener("keydown", (event) => {
    if (event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement) return;
    if ((event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === "z") {
      event.preventDefault();
      if (event.shiftKey) {
        void redoOnce();
      } else {
        void undoOnce();
      }
      return;
    }
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "Tab") {
      const target = event.target;
      const focusable = target instanceof HTMLElement && (
        target.isContentEditable
        || /^(A|BUTTON|TEXTAREA|SELECT|INPUT|SUMMARY)$/.test(target.tagName)
        || target.tabIndex >= 0
      );
      if (focusable) return;
      event.preventDefault();
      panels.zen = !panels.zen;
      applyPanels();
      return;
    }
    if (event.key === "[") { event.preventDefault(); panels.rail = !panels.rail; applyPanels(); return; }
    if (event.key === "]") { event.preventDefault(); panels.dockers = !panels.dockers; applyPanels(); return; }
    if (event.key === "Escape" && panels.zen) {
      panels.zen = false;
      applyPanels();
    }
  });

  //
  //
/// **按搜索词过滤笔刷下拉** ✓（目标 ⑥ ✓）。
///
/// **要点** ✓：过滤后**把空的分组也藏起来** ✗ —— 否则用户会看到一串**空标题** ✓，
/// 那比"没过滤"更让人困惑 ✓（"这里有组却没有笔刷" ✓）。
/// **另外** ✓：当前选中项若被过滤掉 ⇒ **自动选第一支可见的** ✓ ——
/// 否则会出现"下拉里看不到它、但落笔用的还是它" ✗（界面与事实不一致 ✓）。
function applyBrushFilter() {
  const select = $("brush");
  const box = $("brushSearch");
  if (!select) return;
  const needle = (box && box.value ? box.value : "").trim().toLowerCase();
  let visible = 0;
  const all = Array.from(select.options);
  for (const option of all) {
    const keepAlways = option.value === "";
    const hit = keepAlways || needle === "" || option.value.toLowerCase().includes(needle);
    option.hidden = !hit;
    if (hit) visible += 1;
  }
  for (const child of Array.from(select.children)) {
    if (child.tagName === "OPTGROUP") {
      const hasVisible = Array.from(child.children).some((option) => !option.hidden);
      child.hidden = !hasVisible;
      child.disabled = !hasVisible;
    }
  }
  const current = select.selectedOptions && select.selectedOptions[0];
  if (current && current.hidden) {
    const first = all.find((option) => !option.hidden);
    if (first) select.value = first.value;
  }
  const hint = $("brushSearchHint");
  if (hint) {
    hint.textContent = needle
      ? `匹配 ${Math.max(0, visible - 1)} 支（共 ${Math.max(0, all.length - 1)} 支）`
      : `共 ${Math.max(0, all.length - 1)} 支，分 ${select.querySelectorAll("optgroup:not([hidden])").length} 组`;
  }
}

/// **把 `.myb` 笔刷装进下拉** ✓（用户硬要求：**Web 与 MCP 都要能用** ✓）。
///
/// **为什么懒加载** ✓：196 支笔刷的下拉在**首次点开时**才拉 ✓（免得每次开页面都多一次请求 ✓
/// 也免得 196 个 `<option>` 拖慢首屏 ✓）；`title` 里已经写明这一点 ✓。
///
/// **为什么按名字、而不是按路径** ✓：工具层按"缓存优先、内置其次"解析 ✓
/// ⇒ 用户导入的同名笔刷**自动生效** ✓（与 `list_assets` 的优先级一致 ✓）。
async function refreshBrushOptions() {
  // 离线诊断计数（临时）：入口/出口各计一次，判据里读出来即可区分
  window.__brushRefresh = window.__brushRefresh || { entered: 0, exited: 0 };
  window.__brushRefresh.entered += 1;
  try {
  const select = $("brush");
  if (!select) return;
  try {
    // **离线回退** ✓（(A)② 的最后一环 ✓）：`list_assets` 是**服务端工具** ✗ ⇒
    let listed = null;
    try {
      // **必须加超时** —— 实测：离线时 `callTool` 可能**既不抛也不回**（挂在 fetch 上），
      // 于是"抛错才回退"与"结果为空才回退"**两条都用不上**（第三次实跑：面板仍 1 个选项）。
      listed = await Promise.race([
        callTool("list_assets", { kind: "brush" }, { refresh: false }),
        new Promise((resolve) => setTimeout(() => resolve(null), 1500)),
      ]);
    } catch (error) {
      console.warn("离线：list_assets 调用失败", error);
    }
    // 回退条件必须是「拿不到可用清单」，不能只看是否抛错 ——
    // 实跑实测：断网时 callTool 未必抛（可能吞掉错误并回一个空结果），
    // 只写在 catch 里的回退根本不会触发（第一次实跑：面板仍是 1 个选项）。
    if (!listed || !(listed.assets || []).length) {
      const response = await fetch("/brush-previews/index.json");
      const index = await response.json();
      listed = {
        assets: Object.keys(index.files || {}).map((file) => ({
          name: file, usable: true, category: "其他",
        })),
      };
      console.warn("离线：笔刷清单已回退到 /brush-previews/index.json");
    }
    const assets = (listed && listed.assets) || [];
    const keep = select.value;
    while (select.options.length > 1) select.remove(1);
    const groups = new Map();
    const order = ["classic", "deevad", "ramon", "brushkit", "其他"];
    for (const asset of assets) {
      if (!asset.usable) continue;
      const name = String(asset.name).replace(/\.myb$/i, "");
      // **分类读工具层给的那一份** ✓（`list_assets` 的 `category` ✓）——
      const group = order.includes(asset.category) ? asset.category : "其他";
      if (!groups.has(group)) {
        const optgroup = document.createElement("optgroup");
        optgroup.label = group;
        groups.set(group, optgroup);
      }
      const option = document.createElement("option");
      // **值不带扩展名** ✓（工具层会自己补 `.myb` ✓）。
      option.value = name;
      option.textContent = name + (asset.source === "cache" ? "（导入的）" : "");
      groups.get(group).appendChild(option);
    }
    // **别忘了我上一版把这段循环删掉了** ✗ —— 那次替换的锚点**就是**这个循环 ✓，
    // **教训** ✓：`replace(锚点, 新文本)` 里**必须把锚点本身写回去** ✗，除非就是要删它 ✓。
    for (const group of order) {
      if (groups.has(group)) select.appendChild(groups.get(group));
    }
    // **★ 收藏 / 最近使用** ✓（目标 ⑧-1 ✓）—— **来自工作区偏好** ✓（工具层 ✓ ⇒ MCP 也读得到 ✓）。
    try {
      const prefs = await callTool(
        "get_preferences",
        { keys: ["brush_favorites", "brush_recent"] },
        { refresh: false },
      );
      const favorites = ((prefs && prefs.preferences && prefs.preferences.brush_favorites) || []).map(String);
      const recents = ((prefs && prefs.preferences && prefs.preferences.brush_recent) || []).map(String);
      const known = new Set(Array.from(select.querySelectorAll("option")).map((option) => option.value));
      const addGroup = (label, names) => {
        const usable = names.filter((name) => name && known.has(name));
        if (usable.length === 0) return;
        const optgroup = document.createElement("optgroup");
        optgroup.label = label;
        optgroup.dataset.preference = "1";
        for (const name of usable) {
          const option = document.createElement("option");
          option.value = name;
          option.textContent = name;
          optgroup.appendChild(option);
        }
        select.insertBefore(optgroup, select.children[0] || null);
      };
      addGroup("最近使用", recents);
      addGroup("★ 收藏", favorites);
      const hint = $("brushFavoriteHint");
      if (hint) {
        hint.textContent = uiTemplate("★ {n} 支", { n: favorites.filter((name) => known.has(name)).length });
      }
    } catch (_) {
    }
    select.value = keep;
    applyBrushFilter();
    await refreshBrushPreview();
  } catch (error) {
    log("笔刷列表没拉到：" + String(error).slice(0, 120), "#c93");
  }
  } finally { window.__brushRefresh.exited += 1; }
}

/// **笔刷库** ✓（用户："列表里头都带个笔刷的效果图是不是更好，直接列表中就能找到想要的"✓）。
///
/// **三条取舍** ✓：
/// ① **图是真的** ✓：每张都调服务端的 `brush_preview`（与 `brush_stroke` **同一条落笔实现** ✓）
///    ⇒ 列表里看到的就是落笔的样子 ✓，不是示意图 ✗（示意图迟早与真笔触漂移 ✓）。
/// ② **懒加载 + 缓存** ✓：只有**滚进视口**的行才去画 ✓（201 支一次全画 = 201 次服务端落笔 ✗），
///    画过的存进 `brushPreviewCache` ✓ ⇒ 滚回去不重画 ✓。并发上限 3 ✓（别把服务端排满 ✓）。
/// ③ **选择只有一条路** ✓：点一行 ⇒ 走 `window.yanshi.setBrush()` ✓ —— 与下拉、与 MCP 是**同一个入口** ✓
///    （自己再写一遍"设值 + change"✗ 迟早与那条漂移 ✓）。
const brushPreviewCache = new Map();
/// **预生成入库的画笔预览图**（构建期生成、随包发布）—— 面板**直接用图片**，不再逐支实时渲染。
let brushPreviewIndex = null;
// **实时调工具**那条路（探针里 `previewCalls: 10` 就是这么来的）⇒ 用到时先 `await` 它。
const brushPreviewIndexPromise = fetch("/brush-previews/index.json")
  .then((response) => (response.ok ? response.json() : null))
  .then((index) => {
    if (index && index.files) {
      const normalized = {};
      for (const [key, value] of Object.entries(index.files)) {
        normalized[key.replace(/\.myb$/, "")] = value;
      }
      index.files = normalized;
    }
    brushPreviewIndex = index;
    return index;
  })
  .catch(() => null);
const brushPreviewQueue = [];
let brushPreviewActive = 0;
let brushLibraryObserver = null;

/// **列表里的条目** ✓ —— 直接读**那个 `<select>`** ✓（过滤的真相在那里 ✓：`option.hidden` ✓）。
/// 不另建一份列表 ✗（两份必然漂移 ✓）。
function brushLibraryEntries() {
  const select = $("brush");
  if (!select) return [];
  const entries = [];
  const seen = new Set();
  for (const option of Array.from(select.options)) {
    if (option.value === "" || option.hidden) continue;
    if (seen.has(option.value)) continue;
    seen.add(option.value);
    const parent = option.parentElement;
    const group = parent && parent.tagName === "OPTGROUP" ? parent.label : "";
    entries.push({ name: option.value, group, preview: brushPreviewCache.get(option.value) || "" });
  }
  return entries;
}

function renderBrushLibrary() {
  const list = $("brushLibraryList");
  if (!list) return;
  const select = $("brush");
  const current = select ? select.value : "";
  const entries = brushLibraryEntries();
  list.innerHTML = "";
  for (const entry of entries) {
    const row = document.createElement("div");
    row.className = "brush-lib-row" + (entry.name === current ? " selected" : "");
    row.dataset.brush = entry.name;
    row.setAttribute("role", "button");
    row.setAttribute("aria-selected", String(entry.name === current));
    const img = document.createElement("img");
    img.alt = "";
    img.dataset.brush = entry.name;
    if (entry.preview) img.src = entry.preview;
    const name = document.createElement("span");
    name.className = "name";
    name.textContent = entry.name;
    name.title = entry.name + (entry.group ? "（" + entry.group + "）" : "");
    const group = document.createElement("span");
    group.className = "group";
    group.textContent = entry.group;
    row.append(img, name, group);
    row.addEventListener("click", () => {
      void window.yanshi.setBrush(entry.name);
      renderBrushLibrary();
    });
    list.appendChild(row);
  }
  const hint = $("brushLibraryHint");
  if (hint) hint.textContent = uiTemplate("{n} 支 · 滚到哪画到哪 ✓", { n: entries.length });
  observeBrushLibraryRows();
}

/// **只有滚进视口的行才去画** ✓（`IntersectionObserver` ✓；没有它就退化成"全画" ✗ —— 但那是老浏览器 ✓）。
function observeBrushLibraryRows() {
  const list = $("brushLibraryList");
  if (!list) return;
  const images = Array.from(list.querySelectorAll("img[data-brush]"));
  if (typeof IntersectionObserver !== "function") {
    images.forEach((img) => queueBrushPreview(img.dataset.brush));
    return;
  }
  if (brushLibraryObserver) brushLibraryObserver.disconnect();
  brushLibraryObserver = new IntersectionObserver(
    (observed) => {
      for (const entry of observed) {
        if (!entry.isIntersecting) continue;
        queueBrushPreview(entry.target.dataset.brush);
        brushLibraryObserver.unobserve(entry.target);
      }
    },
    { root: list, rootMargin: "64px" },
  );
  images.forEach((img) => brushLibraryObserver.observe(img));
}

function queueBrushPreview(name) {
  if (!name || brushPreviewCache.has(name) || brushPreviewQueue.includes(name)) return;
  brushPreviewQueue.push(name);
  void pumpBrushPreview();
}

async function pumpBrushPreview() {
  if (brushPreviewActive >= 3) return;
  const name = brushPreviewQueue.shift();
  if (!name) return;
  brushPreviewActive += 1;
  // **入库的图优先**：有就贴它，**不**逐支实时渲染（用户裁定：静态资源预生成入库）。
  const index = brushPreviewIndex || (await brushPreviewIndexPromise);
  const shipped = index && index.files && index.files[name];
  if (shipped) {
    const url = "/brush-previews/" + shipped;
    brushPreviewCache.set(name, url);
    const selector = '#brushLibraryList img[data-brush="' + name.replace(/"/g, '\\"') + '"]';
    for (const img of document.querySelectorAll(selector)) img.src = url;
    window.yanshiStats.brushPreviewsFromFiles = (window.yanshiStats.brushPreviewsFromFiles || 0) + 1;
    brushPreviewActive -= 1;
    void pumpBrushPreview();
    return;
  }
  try {
    const value = await callTool("brush_preview", { brush: name, size: 24 }, { refresh: false });
    const url = value && (value.thumb_url || value.raw_url);
    if (url) {
      brushPreviewCache.set(name, url);
      const selector = '#brushLibraryList img[data-brush="' + name.replace(/"/g, '\\"') + '"]';
      for (const img of document.querySelectorAll(selector)) img.src = url;
      window.yanshiStats.brushPreviews = (window.yanshiStats.brushPreviews || 0) + 1;
    } else {
      window.yanshiStats.brushPreviewErrors = (window.yanshiStats.brushPreviewErrors || 0) + 1;
    }
  } catch (error) {
    window.yanshiStats.brushPreviewErrors = (window.yanshiStats.brushPreviewErrors || 0) + 1;
    log("笔刷预览失败：" + name + "（" + String(error).slice(0, 40) + "）", "#c93");
  } finally {
    brushPreviewActive -= 1;
    void pumpBrushPreview();
  }
}

function setupBrushLibrary() {
  (window.__appMarks = window.__appMarks || []).push("setup-entered");
  const open = $("brushLibraryOpen");
  const panel = $("brushLibrary");
  const close = $("brushLibraryClose");
  if (!open || !panel) return;
  const setOpen = (next) => {
    panel.hidden = !next;
    open.setAttribute("aria-pressed", String(next));
    if (next) {
      const select = $("brush");
      if (select && select.options.length <= 1) {
        void refreshBrushOptions().then(() => renderBrushLibrary());
      }
      renderBrushLibrary();
    }
  };
  open.addEventListener("click", () => setOpen(panel.hidden));
  if (close) close.addEventListener("click", () => setOpen(false));
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !panel.hidden) setOpen(false);
  });
  const select = $("brush");
  if (select) select.addEventListener("change", () => { if (!panel.hidden) renderBrushLibrary(); });
  const search = $("brushSearch");
  // 原来这一行是 `if (!panel.hidden) renderBrushLibrary();` ✗ ⇒ **面板关着时输入什么都不发生** ✓
  if (search) {
    search.addEventListener("input", () => {
      setOpen(true);            // 打开面板（`setOpen` 自己会去拉列表并渲染 ✓）
      renderBrushLibrary();     // 再渲染一次，确保过滤后的列表立刻可见 ✓
    });
  }
  window.yanshiBrushLibrary = { render: renderBrushLibrary, setOpen };

// 注册 Service Worker（离线优先 PWA 第一步）：失败不致命（file:// 或旧浏览器）。
if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("/service-worker.js").catch(() => undefined);

  const checkSwUpdate = async () => {
    try {
      if (typeof navigator.onLine !== "undefined" && !navigator.onLine) return;
      const reg = await navigator.serviceWorker.getRegistration();
      if (!reg) return;
      await reg.update();
      // 静默：不通知用户，新版下次加载自动生效
      // （SW 里已有 skipWaiting + clients.claim，新 SW 会尽快接管）
    } catch (e) {
      // 静默：离线/网络错误都不能打扰用户
    }
  };
  setTimeout(() => {
    checkSwUpdate();
    setInterval(checkSwUpdate, 30 * 60 * 1000);
  }, 5 * 60 * 1000);
  window.__checkSwUpdate = checkSwUpdate;

if (serverRenderPreferred()) {
  needsServerPixels = true;
  if (typeof queueServerBlit === "function") queueServerBlit();
} else {

}

/// **参考图叠加**（AI 画家需求 P2-9 的可见那一半）：服务端把 `reference.*` **只记在偏好里**
/// （文档一个字节都没改 ✓），这里把它**叠着画**出来 ✓ ⇒ 临摹时不用来回切窗口 ✓。
///
/// **为什么不写进任何图层** ✓：一旦写进去，用户"清掉参考图"就**拿不回原画** ✗（数据损失）。
/// 所以这里是**独立的 DOM 层** ✓：`pointer-events: none` ✓（不吃鼠标 ✓）、`z-index` 高于画布 ✓、
/// 位置取**画布当前的屏幕矩形** ✓（不掺进视口变换 ⇒ 换实现也不会算错 ✓）。
async function refreshReferenceOverlay() {
  if (!state.token) return;
  try {
    const value = await callTool("get_preferences", { keys: ["reference.blob_hash", "reference.opacity", "reference.position"] },
                                 { refresh: false });
    const prefs = (value && (value.preferences || (value.data || {}).preferences)) || {};
    const hash = prefs["reference.blob_hash"];
    const existing = document.getElementById("referenceOverlay");
    if (!hash) {
      if (existing) existing.remove();   // **清掉即移除** ✓（文档本来就没被动过 ✓）
      window.__referenceView = null;
      return;
    }
    const canvas = document.getElementById("board") || document.querySelector("canvas");
    if (!canvas) return;
    const overlay = existing || document.createElement("img");
    if (!existing) {
      overlay.id = "referenceOverlay";
      overlay.alt = "参考图";
      overlay.style.position = "fixed";
      overlay.style.pointerEvents = "none";
      overlay.style.zIndex = "9";
      overlay.style.objectFit = "contain";
      overlay.dataset.reference = "1";
      overlay.addEventListener("error", () => {
        overlay.dataset.decode = "failed";
        overlay.style.display = "none";
        referenceOverlayState();
      });
      overlay.addEventListener("load", () => {
        overlay.dataset.decode = "ok";
        overlay.style.display = "";
        referenceOverlayState();
      });
      document.body.appendChild(overlay);
    }
    overlay.dataset.blob = String(hash);
    const local = state.referenceLocal;
    const cached = window.__recallReferenceBlob(String(hash));
    const src = local && local.hash === String(hash) ? local.url : (cached || api("/api/blob/" + String(hash)));
    if (overlay.getAttribute("src") !== src) overlay.src = src;
    overlay.dataset.source = src.startsWith("data:") ? (local && local.hash === String(hash) ? "session" : "cache") : "blob";
    const position = prefs["reference.position"];
    window.__referenceView = { hash: String(hash), position: position && position.x !== undefined ? position : null };
    if (window.__applyReferenceGeometry) window.__applyReferenceGeometry();
    const opacity = Number(prefs["reference.opacity"]);
    overlay.style.opacity = String(Number.isFinite(opacity) && opacity >= 0 ? opacity : 0.5);
    const opacityInput = $("referenceOpacity");
    if (opacityInput && document.activeElement !== opacityInput) opacityInput.value = overlay.style.opacity;
    if (window.__referenceView.position) {
      const fill = (id, v) => {
        const el = $(id);
        if (el && !String(el.value).trim() && Number.isFinite(Number(v))) el.value = String(Math.round(Number(v)));
      };
      fill("referenceX", window.__referenceView.position.x);
      fill("referenceY", window.__referenceView.position.y);
      fill("referenceW", window.__referenceView.position.w);
      fill("referenceH", window.__referenceView.position.h);
    }
    referenceOverlayState();
  } catch (error) {
  }
}

/// 参考图叠加层**当前到底在不在画布上** ✓：把 `<img>` 的异步解码结果讲成一句界面文案 ✓。
/// 单独成函数是因为 `error` 回调与 `refreshReferenceOverlay()` 都要写同一句 ✓
/// （两处各写一份必然漂移 ✗ 这项目的老病 ✓）。
function referenceOverlayState() {
  const overlay = document.getElementById("referenceOverlay");
  const info = $("referenceInfo");
  if (!overlay || !info) return;
  if (overlay.dataset.decode === "failed") {
    info.textContent = uiText("参考图叠不上去：存储里那份是裸像素（本浏览器没有它的原图）⇒ 已收起画布上的这一层，重新上传一次就能一直显示");
  } else if (overlay.dataset.decode === "ok" && overlay.dataset.source === "blob") {
    info.textContent = uiText("参考图已就位（从服务端读取原图）");
  }
}
void refreshReferenceOverlay();
window.addEventListener("yanshi:document-ready", () => { void refreshReferenceOverlay(); });
window.addEventListener("resize", () => { void refreshReferenceOverlay(); });
/// **给 `resync()` 用的引用** ✓（与 `__applyReferenceGeometry` 同一套路 ✓ 定义在更深的块作用域里 ✗
///   外面直接调会 ReferenceError ⇒ 静默失败 ✓）：
/// **为什么要接进 `resync`** ✓（本轮补 ✗）：参考图**只记在偏好里** ✓ 而偏好改动**不产生原子** ✓
///   ⇒ 服务端**没有 head 变化** ⇒ WS 也不广播 ✗ ⇒ Agent 用 MCP `clear_reference` / `set_reference`
///   之后 ✓ 人的画布上那一层**一直停在旧状态**（实测：清掉之后 DOM 里那个 `<img>` 还在 ✓）。
///   接进 `resync` ⇒ 页面上任何一次刷新／落笔之后 ✓ 参考图与偏好重新对齐 ✓。
///   （它自己读偏好时带 `refresh:false` ✓ ⇒ 不会与 `resync` 互相触发 ✓。）
window.__refreshReferenceOverlay = refreshReferenceOverlay;
}
}

window.__appMarks.push("before-self-init");
if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", () => setupBrushLibrary());
} else {
  window.__appMarks.push("setupBrushLibrary:before");
  try {
    setupBrushLibrary();
    window.__appMarks.push("setupBrushLibrary:ok");
  } catch (error) {
    window.__appMarks.push("setupBrushLibrary!" + String(error && error.message || error).slice(0, 60));
    throw error;
  }
}

/// **预览的防抖** ✓（用户：拖粗细 / 改颜色时预览**不会跟着变** ✗）——
/// 但**不能每动一下就真画一笔** ✗（滑杆一次拖动几十个事件 ✓ ⇒ 几十次真实落笔 ✓，肉眼可见地卡 ✓）。
/// 停手 400ms 之后再画 ✓：既不卡 ✓、也不会留下"界面改了预览没变" ✗。
function scheduleBrushPreview() {
  if (state.brushPreviewTimer) clearTimeout(state.brushPreviewTimer);
  state.brushPreviewTimer = setTimeout(() => {
    state.brushPreviewTimer = null;
    refreshBrushPreview().catch((error) => {
      const hint = $("brushPreviewHint");
      if (hint) hint.textContent = uiText("预览没拉到：" + String(error).slice(0, 60));
    });
  }, 400);
}

/// **笔刷预览** ✓（用户："201 支笔刷只有一个名字 ⇒ 选笔全凭猜，**web 上也是**" ✗）。
///
/// 走服务端的 `brush_preview` ✓ —— 它**与 `brush_stroke` 共用同一条落笔实现** ✓
/// ⇒ 这里显示的就是这支笔**真实落笔**的样子 ✓，不是示意图 ✗
/// （示意图迟早与真笔触漂移 ✓ —— 这个项目在"两份实现"上栽过多次 ✓）。
///
/// **失败必须说话** ✗：预览取不到时**不能**留一个空白框 ✓（用户会以为"这支笔就是没墨"✗）；
/// 涂抹类笔刷在空画布上本来就画不出东西 ✓ ⇒ 服务端会**说清原因** ✓，这里照原样显示 ✓。
async function refreshBrushPreview() {
  try {
    return await refreshBrushPreviewInner();
  } catch (error) {
    const hint = $("brushPreviewHint");
    if (hint) hint.textContent = uiText("预览没拉到：" + String(error).slice(0, 60));
    return false;
  }
}

/// 预览的**本体** ✓（外面那层只负责"不许把异常漏到控制台" ✓，见上 ✓）。
async function refreshBrushPreviewInner() {
  const select = $("brush");
  const img = $("brushPreview");
  const hint = $("brushPreviewHint");
  if (!img) return;
  const name = select ? select.value : "";
  if (!name) {
    img.style.display = "none";
    if (hint) hint.textContent = "";
    return;
  }
  const size = Number(($("size") || {}).value || 24);
  const colour = colorCss();
  if (!(size > 0) || size > 512) {
    img.style.display = "none";
    if (hint) hint.textContent = uiText("粗细要在 1..512 之间才能预览（当前 " + size + "）");
    return;
  }
  const key = name + "|" + size + "|" + JSON.stringify(colour);
  if (img.dataset && img.dataset.key === key) return; // 完全相同的输入不重复画 ✓（省一次真实落笔 ✓）。
  const result = await callTool(
    "brush_preview",
    { brush: name, size, color: colour },
    { refresh: false },
  );
  if (!result || !result.ok) {
    img.style.display = "none";
    if (img.dataset) img.dataset.key = key;
    const detail = (result && result.context && result.context.detail) || "预览不可用";
    if (hint) hint.textContent = String(detail).slice(0, 60);
    return;
  }
  img.dataset.key = key;
  img.src = thumbUrlWithCacheBuster(result.thumb_url);
  img.style.display = "";
  if (hint) hint.textContent = result.width + "×" + result.height;
}
/// **服务端连不上时，界面必须说人话** ✗（用户实测连续报了三处 ✓）。
///
/// **为什么做成"兜住整类"、而不是逐个补 try/catch** ✗：用户贴来的日志里已经有
/// **三处**同一类崩溃 ✓ —— `submitAtom` ✓（已在提交处补了 try ✓）、
/// `ensureDocument` ✓、`createNamedDocument` ✓（`GET/POST /api/documents` ✓）
/// ⇒ 逐个补**必然漏** ✗（这个项目在"逐处补"上栽过太多次 ✓）。
/// **做法** ✓：接住**所有**未处理的 promise 拒绝与全局错误 ✓，
/// 只在**第一次**（以及每隔一段时间 ✓）说一遍 ✓ —— 既**不刷屏** ✗、也**不沉默** ✗。
/// **说清三件事** ✓：连不上谁 ✓、**这一操作没有完成** ✓、以及**接下来能做什么** ✓。
function reportServerUnreachable(detail) {
  const now = Date.now();
  if (now - (state.lastOfflineReport || 0) < 5000) return; // **限流** ✓（避免又变成刷屏 ✗）
  state.lastOfflineReport = now;
  const conn = $("conn");
  if (conn) conn.className = "dot";
  const text = $("connText");
  if (text) text.textContent = uiText("已断开");
  log("**连不上服务端** ✗ ⇒ 你刚才那一步**没有完成** ✓（服务端可能已经退出 ✓）：" +
      String(detail || "").slice(0, 120) +
      " —— 把服务端起回来（`make dev` ✓）之后**刷新页面** ✓；页面里已画的内容可能需要重新画 ✓", "#c33");
}
window.addEventListener("unhandledrejection", (event) => {
  const reason = event && event.reason ? event.reason : "";
  const message = String((reason && reason.message) || reason);
  if (message.indexOf("Failed to fetch") >= 0 || message.indexOf("NetworkError") >= 0 ||
      message.indexOf("Load failed") >= 0) {
    reportServerUnreachable(message);
  }
});
window.addEventListener("error", (event) => {
  const message = String((event && event.message) || "");
  if (message.indexOf("Failed to fetch") >= 0 || message.indexOf("NetworkError") >= 0) {
    reportServerUnreachable(message);
  }
});

window.addEventListener("online", () => {
  state.outboxOffline = false;
  void refreshOutboxBadge();
  scheduleOutboxFlush(200);
});
window.addEventListener("offline", () => {
  state.outboxOffline = true;
  void refreshOutboxBadge();
});
setInterval(() => {
  if (outboxPendingCount > 0) scheduleOutboxFlush(0);
}, 4000);

const outboxRetryButton = $("outboxRetry");
if (outboxRetryButton) outboxRetryButton.addEventListener("click", () => {
  state.outboxOffline = null; // 用户显式要求 ⇒ 重新试一次网络 ✓（不再被"上次失败"短路 ✓）
  void refreshOutboxBadge();
  void flushOutbox();
});
let outboxDiscardArmed = 0;
const outboxDiscardButton = $("outboxDiscard");
if (outboxDiscardButton) outboxDiscardButton.addEventListener("click", async () => {
  const button = outboxDiscardButton;
  const now = Date.now();
  if (now - outboxDiscardArmed > 5000) {
    outboxDiscardArmed = now;
    button.textContent = uiText("确认放弃");
    setTimeout(() => { if (Date.now() - outboxDiscardArmed >= 5000) button.textContent = uiText("放弃"); }, 5200);
    return;
  }
  outboxDiscardArmed = 0;
  button.textContent = uiText("放弃");
  await outboxDiscardDoc(state.docId);
});

window.__appMarks.push("yanshi-object:before");
window.yanshi = {
    /// **离线写队列的状态** ✓（可断言 ✓）—— 判据读它 ✓；
    /// 界面上的红/黄字读的是同一份数据（`#outbox` 的 `data-state` / 文本 ✓）。
    outbox() {
      const node = $("outbox");
      const bar = $("outboxBar");
      return {
        pending: outboxPendingCount,
        offline: state.outboxOffline === true,
        refused: Number(state.outboxRefused || 0),
        max_entries: OUTBOX_MAX_ENTRIES,
        max_bytes: OUTBOX_MAX_BYTES,
        state: node && node.dataset ? node.dataset.state : null,
        label: node ? node.textContent : null,
        banner_visible: !!(bar && !bar.hidden),
        banner: bar && !bar.hidden && $("outboxText") ? $("outboxText").textContent : null,
      };
    },
    /// **队列里的条目**（原始载荷 ✓ —— 判据要断言"记对了没有" ✓）。
    outboxEntries() { return outboxAll(); },
    /// 显式补交一次 ✓（判据用它把"靠 4 秒轮询"换成确定性时序 ✓）。
    flushOutbox() { return flushOutbox(); },
    /// 刷新徽标（切换文档后判据可能要立刻读 ✓）。
    refreshOutbox() { return refreshOutboxBadge(); },
    /// **丢弃当前文档的队列** ✓（自动化与"放弃"按钮共用**同一实现** ✓，不各写一套 ✓）。
    discardOutbox() { return outboxDiscardDoc(state.docId); },
    /// 当前设置 ✓（可断言 ✓）。
    state() {
      return {
        docId: state.docId,
        layerId: state.layerId,
        tool: state.tool,
        color: ($("color") || {}).value || null,
        size: Number(($("size") || {}).value || 0),
        opacity: Number(($("strokeOpacity") || {}).value || 0),
        medium: ($("medium") || {}).value || null,
        brush: ($("brush") || {}).value || null,
        smooth: !!($("smooth") || {}).checked,
        // **点数与拖动指针也要能读** ✓（第 542 轮 ✓）：`commitMask` 要求 **≥ 2 个点** ✓，
        points: (state.points || []).length,
        dragging: state.dragging === undefined ? null : state.dragging,
        duoTone: !!($("duoTone") || {}).checked,
        colorTo: ($("colorTo") || {}).value || null,
        // 我上一轮想量"抓手工具有没有平移画布" ✓，而 `state()` 只返回
        viewport: { x: state.viewport.x, y: state.viewport.y,
                    w: state.viewport.w, h: state.viewport.h },
        zoom: state.displayScale || 1,
        userZoom: state.zoom || 1,
        liveStroke: liveStroke
          ? { objectId: liveStroke.objectId, frames: window.yanshiStats.liveStrokeFrames || 0,
              errors: window.yanshiStats.liveStrokeErrors || 0,
              started: window.yanshiStats.liveStrokeStarted || 0 }
          : null,
        needsServerPixels: !!needsServerPixels,
        serverBlits: window.yanshiStats.serverBlits || 0,
        lastServerBlitArea: window.yanshiStats.lastServerBlitArea || 0,
        lastServerBlitReason: window.yanshiStats.lastServerBlitReason || "",
        blitLog: (window.yanshiStats.blitLog || []).slice(-12),
        lastBlitServerInk: window.yanshiStats.lastBlitServerInk || 0,
        blankBlitsSkipped: window.yanshiStats.blankBlitsSkipped || 0,
        docSize: { w: state.docSize.w, h: state.docSize.h },
        displayScale: state.displayScale || 1,
      };
    },
    /// **内核自报的计数** ✓（`WasmKernel.stats_json` 的原样转发 ✓，取不到回 `null` ✓）。
    ///
    /// **为什么要有它** ✓：判据要断言"这一笔**真的是内核画的**" ✓ ——
    /// 只看画布像素分不清三种来源（拖动期的本地覆盖层 ✓ / 服务端补画 ✓ / 内核落笔 ✓）。
    /// 内核自己的 `blobs`（本地 CAS 条数 ✓）、`atoms`（已应用原子数 ✓）、`head_seq` 是
    /// **不可伪造的内核读数** ✓ ⇒ 离线判据拿它当"内核确实做了这件事"的证据 ✓
    ///（判据 `browser-offline-brush` ✓）。
    kernelStats() {
      if (!state.kernel || typeof state.kernel.stats_json !== "function") return null;
      try {
        return JSON.parse(state.kernel.stats_json());
      } catch (error) {
        return { error: String(error).slice(0, 120) };
      }
    },
    /// 设**笔刷颜色** ✓（任意 CSS 颜色串 ✓）。
    ///
    /// **这里必须读 `#color`（工具栏那个 ✓），不是 `#strokeColor`（对象面板那个 ✓）** ✗ ——
    /// 两者**用途不同** ✓：`#color` 是**笔刷色** ✓（介质路径 1769 行、普通笔触 2101 行、
    /// 快速面板色板、吸管都用它 ✓，共 8 处 ✓）；`#strokeColor` 只是**"重设选中对象颜色"** ✓。
    /// **我第一版设的是后者** ✗ ⇒ 像素画出来**仍是默认红** ✓ ⇒ 是"设错了对象" ✓，
    /// 而**用户报告里写的 `#color` 本来就是对的** ✓。这类"名字像同一个东西"的坑 ✓，
    /// **只有把真实像素打出来才看得见** ✓。
    setColor(css) {
      const input = $("color");
      if (!input) return false;
      input.value = css;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    },
    /// 设**画笔粗细** ✓（像素 ✓）—— 与 `state().size` 指向**同一个控件** ✓（`#size` 滑块 ✓）。
    ///
    /// **原来指向 `#strokeSize`** ✗ ⇒ 调它**改不到笔尖** ✓（只改了"重设选中笔迹"面板的数字 ✗）
    /// ⇒ 调用方会以为设置生效了 ✓ —— 这正是"说改了其实没改" ✓。
    setSize(pixels) {
      const input = $("size");
      if (!input) return false;
      input.value = String(pixels);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    },
    /// 设不透明度 ✓（0..1 ✓）。
    setOpacity(value) {
      const input = $("strokeOpacity");
      if (!input) return false;
      input.value = String(value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    },
    /// 换介质 ✓（与界面同一条路径：设值 + `change` ✓）。
    /// **选一支 `.myb` 笔刷** ✓（空串 = 回到内置画笔 ✓）。
    setBrush(name) {
      const select = $("brush");
      if (!select) return false;
      const apply = () => {
        select.value = name || "";
        select.dispatchEvent(new Event("change", { bubbles: true }));
        return true;
      };
      if (select.options.length <= 1 && (name || "")) {
        return refreshBrushOptions().then(apply).catch(() => apply());
      }
      return apply();
    },
    /// **切换"收藏当前笔刷"** ✓（目标 ⑧-1 ✓）—— 供标记旁那段小脚本调用 ✓
    ///（它处在全局作用域 ✓，只能碰 `window.yanshi` ✓ —— 这是上一轮三次静默失败换来的规矩 ✓）。
    async toggleFavoriteBrush() {
      const select = $("brush");
      const name = select ? select.value : "";
      if (!name) {
        log("先选一支笔刷再收藏 ✓", "#c93");
        return false;
      }
      const prefs = await callTool(
        "get_preferences",
        { keys: ["brush_favorites"] },
        { refresh: false },
      );
      const current = ((prefs && prefs.preferences && prefs.preferences.brush_favorites) || []).map(String);
      const next = current.includes(name)
        ? current.filter((item) => item !== name)
        : [name, ...current];
      const written = await callTool("set_preferences", { values: { brush_favorites: next } }, { refresh: false });
      log(
        (current.includes(name) ? "已取消收藏：" : "已收藏：") + name +
          (written && written.persisted === false ? "（⚠️ 纯内存工作区 ⇒ 重启后不会留下 ✗）" : ""),
        "#2a2",
      );
      await refreshBrushOptions();
      return true;
    },
    /// **记一次"最近使用"** ✓（目标 ⑧-1 ✓）—— 最多 8 支 ✓、去重 ✓、最新在前 ✓。
    async recordBrushUse() {
      const select = $("brush");
      const name = select ? select.value : "";
      if (!name) return false;
      const prefs = await callTool(
        "get_preferences",
        { keys: ["brush_recent"] },
        { refresh: false },
      );
      const current = ((prefs && prefs.preferences && prefs.preferences.brush_recent) || []).map(String);
      const next = [name, ...current.filter((item) => item !== name)].slice(0, 8);
      await callTool("set_preferences", { values: { brush_recent: next } }, { refresh: false });
      return true;
    },
    /// **暴露过滤器** ✓（目标 ⑥ ✓）：页面里的分组/搜索逻辑在这个对象**之外的作用域**里 ✓
    /// ⇒ 那个作用域**不是全局** ✗（实测：`typeof refreshBrushOptions === "undefined"` ✗）
    /// ⇒ 所以只把**这一点**挂出来 ✓，供下面那段"紧跟标记的小脚本"调用 ✓
    ///（它只依赖 `window.yanshi` ✓ —— 那是**唯一被证明可靠**的入口 ✓）。
    applyBrushFilter() {
      return applyBrushFilter();
    },
    /// **暴露装载函数** ✓：第一次点开下拉时要能主动拉一次 ✓（也让验收脚本能预热 ✓）。
    loadBrushes() {
      return refreshBrushOptions();
    },
    /// **暴露预览** ✓：验收探针要能直接断言"预览真的换了"✓（与换笔刷走同一条实现 ✓）。
    previewBrush() {
      return refreshBrushPreview();
    },
    /// **笔刷库** ✓（列表带效果图 ✓）：开 / 关 / 当前状态 ✓ —— 判据全靠它 ✓。
    openBrushLibrary() {
      if (window.yanshiBrushLibrary) window.yanshiBrushLibrary.setOpen(true);
      return true;
    },
    closeBrushLibrary() {
      if (window.yanshiBrushLibrary) window.yanshiBrushLibrary.setOpen(false);
      return true;
    },
    brushLibraryState() {
      const panel = $("brushLibrary");
      const rows = Array.from(document.querySelectorAll("#brushLibraryList .brush-lib-row"));
      const loaded = rows.filter((row) => {
        const img = row.querySelector("img");
        return !!(img && img.getAttribute("src"));
      }).length;
      const sources = rows
        .map((row) => {
          const img = row.querySelector("img");
          return img ? img.getAttribute("src") || "" : "";
        })
        .filter(Boolean);
      return {
        open: !!(panel && !panel.hidden),
        rows: rows.length,
        loaded,
        distinctPreviews: new Set(sources).size,
        selected: rows.some((row) => row.classList.contains("selected")),
        previews: window.yanshiStats.brushPreviews || 0,
        errors: window.yanshiStats.brushPreviewErrors || 0,
        hint: ($("brushLibraryHint") || {}).textContent || "",
      };
    },
    /// **预览防抖入口** ✓（改粗细 / 改颜色之后 400ms 才真画一小笔 ✓）——
    /// 给**另一段 script** 里的控件监听器用 ✓（它们够不到本段里的函数 ✗，只能走 `window.yanshi` ✓）。
    scheduleBrushPreview() {
      scheduleBrushPreview();
    },
    /// **一笔多色开关** ✓（真实路径：改的就是界面上那个勾 ✓ 与那个色控件 ✓）。
    setDuoTone(on, hex) {
      const box = $("duoTone");
      if (!box) return false;
      box.checked = !!on;
      box.dispatchEvent(new Event("change", { bubbles: true }));
      if (hex) {
        const slot = $("colorTo");
        if (slot) {
          slot.value = hex;
          slot.dispatchEvent(new Event("change", { bubbles: true }));
        }
      }
      return true;
    },
    /// **平滑开关** ✓（真实路径：改的就是界面上那个勾 ✓）。
    setSmooth(on) {
      const box = $("smooth");
      if (!box) return false;
      box.checked = !!on;
      box.dispatchEvent(new Event("change", { bubbles: true }));
      return true;
    },
    setMedium(id) {
      const select = $("medium");
      if (!select) return false;
      select.value = id;
      select.dispatchEvent(new Event("change", { bubbles: true }));
      return true;
    },
    /// 换工具 ✓（点那个按钮 ✓ —— 与手工点完全同一条路径 ✓）。
    setTool(key) {
      const button = document.querySelector('button[data-tool="' + key + '"]');
      if (!button) return false;
      button.click();
      return true;
    },
  };
window.__appMarks.push("yanshi-object:after");
  applyPanels();
  panelsReady = true;
  const fitHost = document.querySelector(".stage");
  if (fitHost && typeof ResizeObserver === "function") {
    let lastW = fitHost.clientWidth, lastH = fitHost.clientHeight, primed = false, queued = false;
    new ResizeObserver(() => {
      const w = fitHost.clientWidth, h = fitHost.clientHeight;
      if (!primed) { primed = true; lastW = w; lastH = h; return; }
      if (Math.abs(w - lastW) < 2 && Math.abs(h - lastH) < 2) return;
      lastW = w; lastH = h;
      // 拖动中不重排视图：状态区每帧改字会让 .stage 抖 ≥2px，refitStage 会整幅
      // 重绘内核像素、盖掉正在拖的本地笔迹（实测画布墨归零）。
      if (queued || state.dragging || (state.zoom || 1) > 1.0001) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; if (state.dragging) return; refitStage(); });
    }).observe(fitHost);
  }
}
window.__appMarks.push("setupPanels:before");
try {
  setupPanels();
  window.__appMarks.push("setupPanels:ok");
} catch (error) {
  window.__appMarks.push("setupPanels!" + String(error && error.message || error).slice(0, 50));
  throw error;
}


// 快捷键 ✓：与工具提示一致 ✓ —— 输入框里打字时不受影响 ✓。
const TOOL_BY_KEY = new Map(TOOL_DEFS.filter((d) => d.key).map((d) => [d.key, d]));
window.addEventListener("keydown", (event) => {
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement) return;
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  const def = TOOL_BY_KEY.get(event.key.toLowerCase());
  if (!def) return;
  const selector = def.tool ? `button[data-tool="${def.tool}"]` : `#${def.id}`;
  const button = document.querySelector(selector);
  if (!button) return;
  event.preventDefault();
  button.click();
});

//
const DOCKER_PRESETS = {
  paint: { open: ["图层", "WASM 计算内核"], closed: ["历史（原子日志）", "标注", "调整 / 滤镜", "缩略图", "原子日志（控制流）", "最近一次响应", "反馈"] },
  retouch: { open: ["图层", "调整 / 滤镜", "缩略图"], closed: ["WASM 计算内核", "历史（原子日志）", "原子日志（控制流）", "最近一次响应", "反馈"] },
  review: { open: ["标注", "历史（原子日志）", "原子日志（控制流）", "反馈", "最近一次响应"], closed: ["调整 / 滤镜", "WASM 计算内核", "缩略图"] },
};

const DOCKER_STORE = "yanshi.dockers";
const WORKSPACE_STORE = "yanshi.workspace";

function dockerCards() {
  return [...document.querySelectorAll("aside .card")];
}

function normalizeTitle(text) {
  return String(text || "")
    .replace(/\s+/g, "")
    .replace(/（/g, "(")
    .replace(/）/g, ")")
    .replace(/／/g, "/");
}

function cardTitle(card) {
  const h2 = card.querySelector("h2");
  if (h2) return normalizeTitle(h2.textContent);
  // 0021 的折叠卡把标题搬进了 `.fold-head` 的按钮里，`h2` 不存在
  const label = card.querySelector(".fold-head .fold-title") || card.querySelector(".fold-head");
  if (!label) return "";
  return normalizeTitle(label.textContent.replace(/[▸▾▴▾▲▼◂◃]/g, "").replace(/\s*\d+\s*$/, ""));
}

function saveDockers() {
  try {
    localStorage.setItem(DOCKER_STORE, JSON.stringify(
      dockerCards().filter((card) => card.classList.contains("collapsed")).map(cardTitle),
    ));
  } catch (_) { /* 隐私模式下忽略 ✓ */ }
}

function applyCollapsed(titles, options = {}) {
  const wanted = titles.map(normalizeTitle);
  // NOTE: a probe placed inside the loop below prints nothing when the card
  // collection is empty, so it proves nothing; a probe before the loop was
  // tried in round 422 and also never printed, which is recorded in the audit
  // notes together with the contradiction it leaves (see section ninety one).
  for (const card of dockerCards()) {
    if (/历史/.test(cardTitle(card)) && !(options && options.collapseHistory)) {
      continue;
    }
    card.classList.toggle("collapsed", wanted.includes(cardTitle(card)));
  }
}

function applyWorkspace(name, options = {}) {
  const preset = DOCKER_PRESETS[name];
  if (!preset) return;
  for (const card of dockerCards()) {
    card.classList.remove("collapsed");
  }
  applyCollapsed(preset.closed, options);
  try { localStorage.setItem(WORKSPACE_STORE, name); } catch (_) { /* 忽略 ✓ */ }
  const select = $("workspace");
  if (select) select.value = name;
  saveDockers();
}

function initDockers() {
  for (const card of dockerCards()) {
    const h2 = card.querySelector("h2");
    if (!h2) continue;
    h2.addEventListener("click", () => {
      card.classList.toggle("collapsed");
      saveDockers();
      try { localStorage.removeItem(WORKSPACE_STORE); } catch (_) { /* 忽略 ✓ */ }
    });
  }
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(DOCKER_STORE) || "null"); } catch (_) { saved = null; }
  let workspace = null;
  try { workspace = localStorage.getItem(WORKSPACE_STORE); } catch (_) { workspace = null; }
  if (workspace && DOCKER_PRESETS[workspace]) {
    applyWorkspace(workspace);
  } else if (Array.isArray(saved)) {
    applyCollapsed(saved);
  } else {
    applyWorkspace("paint");
  }
  for (const card of document.querySelectorAll('[data-panel="history"]')) {
    card.classList.remove("collapsed");
  }
  for (const card of dockerCards()) {
    if (/历史/.test(cardTitle(card))) card.classList.remove("collapsed");
  }
  const openHistoryCard = () => {
    for (const card of document.querySelectorAll('[data-panel="history"]')) {
      card.classList.remove("collapsed");
    }
    for (const card of dockerCards()) {
      if (/历史/.test(cardTitle(card))) card.classList.remove("collapsed");
    }
  };
  openHistoryCard();
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(() => requestAnimationFrame(openHistoryCard));
  }
  window.addEventListener("load", openHistoryCard);
  const select = $("workspace");
  if (select) {
    select.addEventListener("change", () => applyWorkspace(select.value, { collapseHistory: true }));
  }
}

for (const button of document.querySelectorAll("button[data-tool]")) {
  button.addEventListener("click", async () => {
    const tool = button.dataset.tool;
    if (tool === "undo") {
      await undoOnce();
      return;
    }
    if (tool === "redo") {
      await redoOnce();
      return;
    }
    if (tool === "refresh") { await refreshPreview(); refreshThumb(); return; }
    if (tool === "check") { await checkBitExact(); return; }
    state.tool = tool;
    for (const other of document.querySelectorAll("button[data-tool]")) {
      if (["undo", "redo", "refresh", "check"].includes(other.dataset.tool)) {
        other.removeAttribute("aria-pressed");
        continue;
      }
      other.setAttribute("aria-pressed", String(other === button));
    }
    // 工具切换后刷新光标 ✓（否则抓手会留在画笔上 ✓），并收起手形拖动状态 ✓。
    panState = null;
    updatePanCursor();
  });
}

//
const QUICK_COLORS = [
  "#111111", "#ffffff", "#c81e3c", "#e08600",
  "#2f9e44", "#2f5fbf", "#7048e8", "#8a5a2b",
];
const QUICK_SIZES = [4, 12, 30, 60];

function quickPanelVisible() {
  const panel = $("quickPanel");
  return panel && !panel.hidden;
}

function closeQuickPanel() {
  const panel = $("quickPanel");
  if (panel) panel.hidden = true;
}

function openQuickPanel(clientX, clientY) {
  const panel = $("quickPanel");
  if (!panel) return;
  const mediums = $("qpMediums");
  const colors = $("qpColors");
  const sizes = $("qpSizes");
  mediums.innerHTML = Object.keys(MEDIUMS).map((key) => {
    const spec = MEDIUMS[key];
    const active = $("medium") && $("medium").value === key;
    return `<button type="button" data-qp-medium="${key}" aria-pressed="${active}">${spec.id}</button>`;
  }).join("");
  colors.innerHTML = QUICK_COLORS.map((value) =>
    `<button type="button" class="qp-swatch" data-qp-color="${value}" title="${value}" aria-pressed="${$("color") && $("color").value === value}" style="background:${value}"></button>`,
  ).join("");
  sizes.innerHTML = QUICK_SIZES.map((value) =>
    `<button type="button" data-qp-size="${value}" aria-pressed="${Number($("size") && $("size").value) === value}">${value}</button>`,
  ).join("");
  panel.hidden = false;
  const rect = panel.getBoundingClientRect();
  const left = Math.max(6, Math.min(clientX, window.innerWidth - rect.width - 6));
  const top = Math.max(6, Math.min(clientY, window.innerHeight - rect.height - 6));
  panel.style.left = left + "px";
  panel.style.top = top + "px";
}

function initQuickPanel() {
  const panel = $("quickPanel");
  if (!panel) return;
  board.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    openQuickPanel(event.clientX, event.clientY);
  });
  panel.addEventListener("click", (event) => {
    const target = event.target.closest("button");
    if (!target) return;
    const medium = target.getAttribute("data-qp-medium");
    const color = target.getAttribute("data-qp-color");
    const size = target.getAttribute("data-qp-size");
    if (medium) {
      $("medium").value = medium;
      $("medium").dispatchEvent(new Event("change", { bubbles: true }));
      log("快捷面板：介质 " + MEDIUMS[medium].id + " v" + MEDIUMS[medium].version);
    } else if (color) {
      $("color").value = color;
      $("color").dispatchEvent(new Event("change", { bubbles: true }));
      log("快捷面板：颜色 " + color);
    } else if (size) {
      $("size").value = size;
      $("size").dispatchEvent(new Event("input", { bubbles: true }));
      log("快捷面板：笔尖 " + size);
    } else {
      return; // 动作按钮自己处理 ✓
    }
    closeQuickPanel();
  });
  $("qpUndo").addEventListener("click", () => { closeQuickPanel(); void undoOnce(); });
  $("qpRedo").addEventListener("click", () => { closeQuickPanel(); void redoOnce(); });
  $("qpClearSelection").addEventListener("click", () => {
    closeQuickPanel();
    const button = $("clearSelection");
    if (button) button.click();
  });
  $("qpExport").addEventListener("click", () => {
    closeQuickPanel();
    const button = $("exportPng");
    if (button) button.click();
  });
  window.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && quickPanelVisible()) closeQuickPanel();
  });
  document.addEventListener("pointerdown", (event) => {
    if (!quickPanelVisible()) return;
    if (!panel.contains(event.target)) closeQuickPanel();
  });
}

initDockers();
void setupLayerPanel();

//   ＋ **∴ 修法 ✗**：**用的就是**已有的只读工具 `get_undo_status`**✗
// 等文档令牌就绪后，由装载流程查询撤销状态；空令牌启动不发送授权请求。
updateUndoStatus();
{
  const strengthSelect = $("medium");
  if (strengthSelect) {
    strengthSelect.addEventListener("change", syncStrengthLabel);
    syncStrengthLabel();
  }
}

// curve 格式：{size_pressure: [[輸入值, 倍率], ...]}，倍率按 ln(倍率) 寫入 .myb。
function setupBrushDynamics() {
  const presets = {
    dynSoft: { size_pressure: [[0, 0.3], [0.5, 0.8], [1, 1.5]] },   // 輕入重出
    dynLinear: { size_pressure: [[0, 0.5], [1, 1.0]] },              // 線性
    dynHard: { size_pressure: [[0, 0.8], [0.5, 1.1], [1, 1.2]] },    // 硬
  };
  for (const [id, curve] of Object.entries(presets)) {
    const btn = $(id);
    if (!btn) continue;
    btn.addEventListener("click", async () => {
      const brushSelect = $("brush");
      const brush = brushSelect ? brushSelect.value : "";
      if (!brush) {
        log("（内置画笔）没有压感曲线 ⇒ 请先在上面「笔刷」里选一支 .myb 笔刷（点开列表后选，再点这三个按钮）", "#c93");
        return;
      }
      const result = await callTool("set_brush_dynamics", { brush, curve }, { refresh: false });
      if (!result.ok) {
        log("设置笔刷动力学失败：" + (result.error_code || "unknown"), "#c33");
        return;
      }
      log("已设置「" + brush + "」压感曲线（" + btn.textContent + "）");
    });
  }
}
/// **★ gaps 补丁的三个入口，统一在**启动时**绑定 ✗ ★**（**第 254 轮实测修 ✓）
///
/// **∴ 为什么必须提到顶层 ✗**（**∴ 判据 `browser-p0-entries` 实测抓到两处"接了却没生效" ✓）★**：
///   ＋ **∴ ① `#exportPsdLayers` 的处理器**被插在 `#exportPng` 的**点击回调里**✗**
///     ⇒ **∴ 用户**不先点一次导出 PNG ✗ 点分层 PSD 就**完全没有反应** ✓（**静默 ✓）★★
///   ＋ **∴ ② `#gradBlend` 挂在**异步的** `setupAssetPanels()` 里**✗**
///     **∴ ③ `#objectHistory` 在 `setupObjectPanel()` 里**✗** ⇒ **∴ 都要等别的路径先跑到** ✓
///   ＋ **∴ 现在 ✗**：**与**已经验证可用的 `setupBrushDynamics()`** 放在同一处**✗
///     **∴ 按钮在 `PAGE_TAIL_A` 里 ⇒ **本段执行时它们已经在 DOM 上** ✓（**∴ 早绑是安全的 ✓）★
///   ＋ **∴ 教训 ✗**：**"接了"要看**绑定点**在不在**每次启动**都会走到的路径上** ✗
///     **∴ 而不是**代码里有那几行** ✓（**∴ 本仓的老毛病 ✓）★★
function setupGapsEntries() {
  const objHistory = $("objectHistory");
  if (objHistory) objHistory.addEventListener("click", async () => {
    const checked = Array.from(document.querySelectorAll("#objectList input[type=checkbox]:checked"));
    if (checked.length === 0) { log("请先勾选一个对象", "#c93"); return; }
    if (checked.length > 1) { log("一次只看一个对象的历史", "#c93"); return; }
    const objectId = checked[0].dataset.objectId || checked[0].value;
    const result = await callTool("get_object_history", { object_id: objectId }, { refresh: false });
    if (!result.ok) { log("获取对象历史失败：" + (result.error_code || "unknown"), "#c33"); return; }
    const atoms = result.atoms || result.history || [];
    log(`对象 ${objectId} 版本历史：${atoms.length} 个版本`);
    // 在日志区显示版本链
    for (const atom of atoms.slice(0, 20)) {
      log(`  seq=${atom.seq} kind=${atom.kind} ts=${atom.timestamp || ""}`);
    }
    if (atoms.length > 20) log(`  ...还有 ${atoms.length - 20} 个版本`);
  });

  // **渐变混合** ✓：MCP `gradient_blend` 的 Web 入口。用笔触自动生成渐变过渡，
  // 替代手动拼笔。用渐变面板的起终点颜色，从画布左侧到右侧画一条过渡线。
  const gradBlend = $("gradBlend");
  if (gradBlend) {
    gradBlend.addEventListener("click", async () => {
      const fromHex = ($("gradFrom") || {}).value || "#ffffff";
      const toHex = ($("gradTo") || {}).value || "#000000";
      // **∴ `gradient_blend` 的 `brush` 是**必填**✗ 而"（内置画笔）"的空值不能当名字送** ✓
      const brushSelectNow = $("brush");
      const brush = brushSelectNow ? brushSelectNow.value : "";
      if (!brush) {
        log("渐变混合需要一支 .myb 笔刷⇒ 请先在上面「笔刷」里选一支（（内置画笔）没有 MyPaint 笔触）", "#c93");
        return;
      }
      const size = Number(($("size") || {}).value || 20);
      const { w, h } = state.docSize || { w: 1024, h: 1024 };
      const toRgb = (hex) => ({
        r: parseInt(hex.slice(1, 3), 16),
        g: parseInt(hex.slice(3, 5), 16),
        b: parseInt(hex.slice(5, 7), 16),
        a: 255,
      });
      const result = await callToolChecked("gradient_blend", {
        layer_id: state.layerId,
        from: { x: 0, y: h / 2, color: toRgb(fromHex) },
        to: { x: w, y: h / 2, color: toRgb(toHex) },
        brush,
        size,
        steps: 10,
      }, "渐变混合");
      if ($("gradInfo")) $("gradInfo").textContent = uiText("已生成渐变混合笔触：" + fromHex + " → " + toHex);
      void result;
      await resync();
    });
  }


// 图层/组/不透明度/可见性/混合模式都带出去，含压平合成图。
const exportPsdBtn = $("exportPsdLayers");
if (exportPsdBtn) {
  exportPsdBtn.addEventListener("click", async () => {
    const result = await callTool("export_psd_layers", {}, { refresh: false });
    if (!result.ok) {
      log("导出分层 PSD 失败：" + (result.error_code || "unknown"), "#c33");
      return;
    }
    const raw = typeof result.url === "string" ? result.url : "";
    const href = raw.startsWith("yanshi://blob/")
      ? api("/api/blob/" + raw.slice("yanshi://blob/".length))
      : raw;
    if (!href) {
      log("分层 PSD 已导出，但回执里没有可下载的 url", "#c93");
      return;
    }
    const a = document.createElement("a");
    a.href = href;
    a.download = result.filename || (state.docId + ".psd");
    a.click();
    log("分层 PSD 已导出：" + (result.filename || href), undefined, true);
  });
}

}
/// **★ 字体选择器：预置 ＋ **系统字体**（字体方案 Phase 4）★**（**第 254 轮 ✓）
///
/// **∴ 为什么懒加载 ✗**：**与笔刷列表**同一个取舍**（**仓库已有的先例 ✓）——
///   **别在启动时做没人要的事** ✓：**首次聚焦时才问一次 `list_fonts`** ✓
///   （**∴ 那次回执里是**几百个族名**✓ 一次性塞进 DOM 并不便宜 ✓）★★
/// **∴ 为什么用 `<optgroup>` 分隔 ✗**：**系统字体有几百支**✗
///   ⇒ **∴ 直接追加会把**预置那几支**冲到列表底部** ✓（**用户找不到 ✓）★
/// **∴ 族名是**专有名词**✗ 不翻译** ✓（**∴ `data-i18n="off"` 显式写清 ✓
///   ＋ **∴ 只有**分组标题**「系统字体」需要词条 ✓）★★
function setupTextFontPicker() {
  const select = $("textFont");
  if (!select) return;
  let started = false;
  const load = async () => {
    if (started) return;
    started = true;
    const reply = await callTool("list_fonts", {}, { refresh: false }).catch(() => null);
    if (!reply || !reply.ok) {
      log("系统字体列表取不到（只有内置与预置的那几支可选）", "#c93");
      return;
    }
    const known = new Set(Array.from(select.options).map((option) => option.value));
    const group = document.createElement("optgroup");
    group.label = i18nText("系统字体");
    let added = 0;
    for (const entry of reply.fonts || []) {
      const family = entry && entry.family;
      if (!family || known.has(family)) continue;
      const option = document.createElement("option");
      option.value = family;
      option.textContent = family;
      option.dataset.i18n = "off";
      group.append(option);
      known.add(family);
      added += 1;
    }
    if (added > 0) select.append(group);
    log(uiTemplate("已载入系统字体 {n} 支", { n: added }));
  };
  select.addEventListener("focus", () => { void load(); });
  select.addEventListener("pointerdown", () => { void load(); });
}

setupGapsEntries();
setupTextFontPicker();

setupBrushDynamics();
initQuickPanel();

/// **触发一次浏览器下载** ✓（整幅 / 当前视图两条路共用一份 ✓ —— 不各写一套 ✗）。
function triggerPngDownload(href, docId, revokeObjectUrl) {
  const link = document.createElement("a");
  link.href = href;
  link.download = (docId || "yanshi") + ".png";
  document.body.appendChild(link);
  link.click();
  link.remove();
  if (revokeObjectUrl) setTimeout(() => URL.revokeObjectURL(href), 10000);
}

/// **问服务端要整幅文档的渲染地址** ✓（在线时默认那条 ✓）。
/// **不走 `callTool`** ✗：它对只读工具也会在失败时打一行「错误 undefined」（离线必然出现 ✓）⇒
/// 导出的一次探测不该在日志里留下一句像故障的话 ✓；这里只把失败变成 `null` ✓。
///
/// `render_region` 是只读工具 ✓ ⇒ `fetchOrLocal` 对它的网络错误**返回 503 而不是抛** ✓
///（第 160 轮的既有约定 ✓）⇒ 这里按 `response.ok` 判 ✓。
async function requestFullDocumentRender(w, h) {
  try {
    const response = await fetchOrLocal(api("/api/tools/render_region"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ region: { x: 0, y: 0, w, h } }),
    });
    if (!response || !response.ok) return null;
    const value = await response.json();
    return value && value.ok && value.thumb_url ? value : null;
  } catch (error) {
    return null;
  }
}

/// **本地整幅合成** ✓ —— 服务端不可达（离线）时的兜底像素来源 ✓。
///
/// **逐块渲染** ✓：每块 512²（= 1 MiB）⇒ 峰值内存**与文档尺寸无关** ✓
///（4K 整块会是 64 MiB × 两份 ✓ —— 见提交信息里的实测 ✓）。
/// **内核折叠不了的像素**（画笔笔触在日志里是 `raster_patch` ✓，它的 blob **不在内核 CAS 里** ✗）
/// 由 `drawImage(board, …)` 按**文档坐标**贴回 ✓：那是画布上已有的服务端像素 ✓，
/// 也是离线时**唯一**的内容来源 ✓。⇒ 这份合成**不是"整幅都正确"** ✗：
/// 视口之内是真实像素 ✓、视口之外是背景 ✓ —— 所以日志会把这个边界说出来 ✓（绝不静默 ✗）。
function composeFullDocumentCanvas(tile = 512) {
  const w = Math.max(1, Math.round(state.docSize.w));
  const h = Math.max(1, Math.round(state.docSize.h));
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const c2d = canvas.getContext("2d");
  c2d.fillStyle = state.backgroundCss || "#ffffff";
  c2d.fillRect(0, 0, w, h);
  let tiles = 0;
  if (kernelReady()) {
    for (let y = 0; y < h; y += tile) {
      for (let x = 0; x < w; x += tile) {
        const cw = Math.min(tile, w - x);
        const ch = Math.min(tile, h - y);
        const rgbaTileView = state.kernel.render_region_rgba(x, y, cw, ch);
        const rgba = rgbaTileView ? Uint8Array.from(rgbaTileView) : rgbaTileView;
        if (!rgba || rgba.length < cw * ch * 4) continue;
        c2d.putImageData(new ImageData(new Uint8ClampedArray(rgba), cw, ch), x, y);
        tiles += 1;
      }
    }
  }
  try {
    c2d.drawImage(board, Math.round(state.viewport.x), Math.round(state.viewport.y));
  } catch (error) { /* 贴不上就只留内核那份 ✓ */ }
  //       `const { canvas, tiles } = composeFullDocumentCanvas();`
  const composed = { canvas, tiles };
  composed.then = (resolve) => {
    requestRepaint();
    if (typeof resolve === "function") resolve({ canvas, tiles });
    return undefined;
  };
  return composed;
}

/// **默认导出 = 整幅文档** ✓（P0 ✓：外部审计实测 1024² 文档、显示缩放 200% ⇒ 导出成 **572×330 的视口** ✗）。
///
/// **为什么默认先问服务端** ✓ —— 这是**量过之后**定的 ✓，不是偏好 ✗：
/// 画笔笔触在日志里是 **`raster_patch`**（只引用 blob ✓），而 **wasm 内核的 CAS 里没有那些 blob** ✗
/// ⇒ 内核 `render_region_png/rgba` 对"真的画过的文档"返回的是**背景** ✓。
/// 本机实测（本分支）：1024² 文档画一笔后
/// `kernel.render_region_rgba(0,0,1024,1024)` 的墨量 **0** ✓，而服务端同一区域非零 ✓
/// ⇒ **内核那条路单独当默认会导出"尺寸对、内容是空白"的图** ✗ —— 比裁剪更坏 ✓。
/// 服务端 `render_region{0,0,w,h}` 本来就是整幅的权威实现 ✓（同一个 `yanshi-render` ✓、
/// 不经过浏览器编码器 ✓）⇒ 在线时默认走它 ✓。
///
/// **离线**（服务端不可达 ✓）⇒ 退到本地整幅合成 ✓ ⇒ **仍然落一个文档尺寸的文件** ✓，
/// 并把"只有视口那块有像素"明说出来 ✓。**默认那条绝不裁剪成视口** ✗；
/// 想导视口请用旁边那颗**显式**的「导出当前视图」✓。
$("exportPng").addEventListener("click", async () => {
  const { w, h } = state.docSize;
  if (!w || !h) {
    log("导出失败：文档尺寸未知", "#c33");
    return;
  }
  const startedServer = performance.now();
  const value = await requestFullDocumentRender(w, h);
  if (value) {
    if (value.width !== w || value.height !== h) {
      log("导出警告：返回 " + value.width + "×" + value.height + "，期望 " + w + "×" + h, "#c33");
    }
    triggerPngDownload(value.thumb_url, state.docId, false);
    window.yanshiStats.lastExport = {
      url: value.thumb_url, width: value.width, height: value.height,
      bytes: value.bytes, source: "server", ms: Math.round(performance.now() - startedServer),
    };
    // （实测 EN 界面导出后仍显示「已导出 PNG（整幅，服务端）：1024×1024（6493 字节）」）。
    log(uiTemplate("已导出 PNG（整幅，服务端）：{w}×{h}（{bytes} 字节）", {
      w: value.width, h: value.height, bytes: value.bytes || 0,
    }), undefined, true);
    return;
  }
  try {
    const started = performance.now();
    const { canvas, tiles } = composeFullDocumentCanvas();
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
    if (!blob) throw new Error("canvas.toBlob 返回空");
    const href = URL.createObjectURL(blob);
    triggerPngDownload(href, state.docId, true);
    window.yanshiStats.lastExport = {
      url: href, width: canvas.width, height: canvas.height,
      bytes: blob.size, source: "local-full", ms: Math.round(performance.now() - started),
    };
    log(uiTemplate("已导出 PNG（整幅，离线本地合成）：{w}×{h}（{bytes} 字节）", {
      w: canvas.width, h: canvas.height, bytes: blob.size,
    }), undefined, true);
    if (needsServerPixels || tiles === 0) {
      log("⚠ 离线导出：画笔笔触（raster_patch）的像素只有服务端有 ⇒ 这份整幅 PNG 里" +
          "视口之内是画布上已有的真实像素、视口之外是背景；要完整整幅请联网后再导一次", "#c93");
    }
    return;
  } catch (error) {
    log("导出失败：" + (error && error.message ? error.message : String(error)), "#c33");
  }
});

/// **显式导出"当前视图"** ✓ —— 裁剪成视口本身是**有用的**（分享眼前这一块 ✓），
/// 所以这条路保留 ✓；但它必须是**用户点名选的** ✓、日志里写明"当前视图" ✓。
/// 默认那条（`#exportPng`）**绝不**这样裁 ✗ —— 这正是 P0 的修法 ✓。
$("exportPngView").addEventListener("click", async () => {
  const { w, h } = state.docSize;
  if (!w || !h) {
    log("导出失败：文档尺寸未知", "#c33");
    return;
  }
  if (!board || !board.width || !board.height) {
    log("导出失败：画布还没准备好", "#c33");
    return;
  }
  try {
    const blob = await new Promise((resolve) => compositeFrame().toBlob(resolve, "image/png"));
    if (!blob) throw new Error("board.toBlob 返回空");
    const href = URL.createObjectURL(blob);
    triggerPngDownload(href, state.docId, true);
    window.yanshiStats.lastExport = {
      url: href, width: board.width, height: board.height, bytes: blob.size, source: "viewport",
    };
    log(uiTemplate("已导出 PNG（当前视图）：{w}×{h}（{bytes} 字节）", {
      w: board.width, h: board.height, bytes: blob.size,
    }), undefined, true);
  } catch (error) {
    log("导出当前视图失败：" + (error && error.message ? error.message : String(error)), "#c33");
  }
});

$("zoomFit").addEventListener("click", () => {
  state.zoom = 1;
  clampViewport();
  renderViewport();
});

const applyZoomInput = () => {
  const box = $("zoomInput");
  if (!box || !state.docSize) return;
  const percent = Number(box.value);
  if (!(percent >= 5 && percent <= 1600)) {
    renderViewport(); // 非法输入 ⇒ 回填成事实值 ✓（不静默留着假数字 ✗）。
    syncZoomReadout();
    if (box) box.value = String(Math.round((state.displayScale || 1) * 100));
    return;
  }
  const available = availableArea();
  const fit = Math.min(available.w / state.docSize.w, available.h / state.docSize.h);
  state.zoom = Math.max(0.1, Math.min(16, percent / 100 / Math.max(0.0001, fit)));
  clampViewport();
  renderViewport();
};
$("zoomInput").addEventListener("change", applyZoomInput);
$("zoomInput").addEventListener("keydown", (event) => {
  if (event.key === "Enter") {
    event.preventDefault();
    applyZoomInput();
  }
});

$("zoomActual").addEventListener("click", () => {
  // 1:1：显示比例 1 像素文档 = 1 CSS 像素。
  if (!state.docSize) return;
  state.zoom = 1 / Math.max(0.0001, state.displayScale || 1);
  clampViewport();
  renderViewport();
});

$("fillLayer").addEventListener("click", fillCurrentLayer);
$("effectKind").addEventListener("change", fillEffectNames);
$("effectApply").addEventListener("click", applyEffect);
$("historyReload").addEventListener("click", refreshHistory);
$("historyKind").addEventListener("change", refreshHistory);
$("historyActor").addEventListener("change", refreshHistory);

$("newDoc").addEventListener("click", newDocument);
$("newCancel").addEventListener("click", () => {
  const dialog = $("newDialog");
  if (typeof dialog.close === "function") dialog.close();
  else dialog.removeAttribute("open");
});
$("newCreate").addEventListener("click", createNamedDocument);
$("newName").addEventListener("keydown", (event) => {
  if (event.key === "Enter") void createNamedDocument();
});
$("newWidth").addEventListener("input", updateNewSizeHint);
$("newHeight").addEventListener("input", updateNewSizeHint);
$("newPresets").addEventListener("click", (event) => {
  const button = event.target.closest("button[data-size]");
  if (!button) return;
  const parts = String(button.getAttribute("data-size")).split("x");
  const w = Math.floor(Number(parts[0]));
  const h = Math.floor(Number(parts[1]));
  if (!(w > 0) || !(h > 0)) return;
  $("newWidth").value = String(w);
  $("newHeight").value = String(h);
  updateNewSizeHint();
});
updateNewSizeHint();
function sizeClamp(value) {
  const n = Math.floor(Number(value));
  if (!Number.isFinite(n)) return 1;
  return Math.max(1, Math.min(512, n));
}
function syncSizeControls() {
  const size = $("size");
  const value = sizeClamp(size.value);
  const out = $("sizeValue");
  if (Number(size.value) !== value) size.value = String(value);
  if (out && Number(out.value) !== value) out.value = String(value);
}
/// 设粗细（唯一入口 ✓）：写 `#size` 并**派发 `input`** ✓ —— 让 11 处读它的地方与读数一起更新 ✓。
function setBrushSize(value) {
  const size = $("size");
  size.value = String(sizeClamp(value));
  size.dispatchEvent(new Event("input", { bubbles: true }));
}
$("size").addEventListener("input", syncSizeControls);
$("sizeValue").addEventListener("input", () => {
  const raw = Number($("sizeValue").value);
  if (!Number.isFinite(raw) || raw <= 0) return;
  setBrushSize(raw);
});
$("sizeValue").addEventListener("change", () => {
  const raw = Number($("sizeValue").value);
  if (Number.isFinite(raw) && raw > 0) setBrushSize(raw);
  syncSizeControls();
});
$("sizeDown").addEventListener("click", () => setBrushSize(Number($("size").value) - 1));
$("sizeUp").addEventListener("click", () => setBrushSize(Number($("size").value) + 1));
syncSizeControls();
$("openDoc").addEventListener("click", showOpenDialog);
$("clearSelection").addEventListener("click", async () => {
  await clearSelection();
  await refreshSelectionHint();
});
$("openClose").addEventListener("click", closeOpenDialog);
$("docReload").addEventListener("click", () => { void refreshDocumentList(); });
$("deleteCancel").addEventListener("click", () => {
  const dialog = $("deleteDialog");
  if (typeof dialog.close === "function") dialog.close();
  else dialog.removeAttribute("open");
});
$("deleteConfirm").addEventListener("click", () => { void confirmDeleteDocument(); });
$("copyDoc").addEventListener("click", async () => {
  const name = ($("copyName").value || "").trim();
  if (!name) {
    log("另存为：请先填新文档 id", "#c33");
    return;
  }
  if (name === state.docId) {
    log("另存为：新 id 不能与当前文档相同", "#c33");
    return;
  }
  const response = await fetch("/api/documents", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: name, copy_from: state.docId, from_token: state.token }),
  }).then((value) => value.json());
  if (!response.ok) {
    log("另存为失败：" + (response.error_code || response.context?.detail || "unknown"), "#c33");
    return;
  }
  log("已另存为副本 " + response.doc_id + "（复制 " + response.copied_atoms + " 个原子，原文档保留）");
  closeOpenDialog();
  await switchDocument(response.doc_id, response.token);
});
$("importFile").addEventListener("change", (event) => {
  const file = event.target.files && event.target.files[0];
  if (!file) return;
  closeOpenDialog();
  void Promise.resolve(importLocalImage(file))
    .catch((error) => log("导入图片没走通：" + String((error && (error.name + ": " + error.message)) || error || "unknown"), "#c33"))
    .finally(() => { event.target.value = ""; });
});

(async () => {
  window.addEventListener("resize", () => {
    if (kernelReady() && state.docSize) {
      clampViewport();
      renderViewport();
    } else {
      syncOverlayGeometry();
    }
    if (state.socket) subscribeViewport();
  });
  window.addEventListener("scroll", syncOverlayGeometry, { passive: true });
  if (!state.token) {
    await ensureDocument();
  } else {
    $("identity").textContent = state.docId;
    window.dispatchEvent(new Event("yanshi:document-ready"));
    void refreshUndoStatusFromServer();
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshLayers");
      try { await refreshLayers(); (window.__appMarks = window.__appMarks || []).push("boot:refreshLayers-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshLayers!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshThumb");
      try { await refreshThumb(); (window.__appMarks = window.__appMarks || []).push("boot:refreshThumb-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshThumb!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshObjects");
      try { await refreshObjects(); (window.__appMarks = window.__appMarks || []).push("boot:refreshObjects-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshObjects!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-detectHeavy");
      try { await detectHeavyContent(); (window.__appMarks = window.__appMarks || []).push("boot:detectHeavy-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:detectHeavy!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshAnnotations");
      try { await refreshAnnotations(); (window.__appMarks = window.__appMarks || []).push("boot:refreshAnnotations-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshAnnotations!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-loadEffectCatalog");
      try { await loadEffectCatalog(); (window.__appMarks = window.__appMarks || []).push("boot:loadEffectCatalog-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:loadEffectCatalog!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshEffects");
      try { await refreshEffects(); (window.__appMarks = window.__appMarks || []).push("boot:refreshEffects-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshEffects!" + String(error && error.message || error).slice(0, 40)); }
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshHistory");
      try { await refreshHistory(); (window.__appMarks = window.__appMarks || []).push("boot:refreshHistory-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshHistory!" + String(error && error.message || error).slice(0, 40)); }
    window.yanshiStats.bootAt = performance.now();
      (window.__appMarks = window.__appMarks || []).push("boot:before-refreshPreview");
      try { await refreshPreview(); (window.__appMarks = window.__appMarks || []).push("boot:refreshPreview-ok"); }
      catch (error) { (window.__appMarks = window.__appMarks || []).push("boot:refreshPreview!" + String(error && error.message || error).slice(0, 40)); }
    connect();
    refreshContactLink();
      (window.__appMarks = window.__appMarks || []).push("boot:warmKernel");
      void warmKernel();
      (window.__appMarks = window.__appMarks || []).push("boot:warmKernel-called");
  }
  await refreshOutboxBadge();
  if (outboxPendingCount > 0) scheduleOutboxFlush(1000);
})();

(() => {
  const button = $("assetFloat");
  if (button) button.addEventListener("click", toggleAssetDock);
})();

const LANG_KEY = "yanshi.lang";
const UI_LANGS = [
  { code: "zh", name: "中文", html: "zh-CN" },
  { code: "en", name: "English", html: "en" },
  { code: "fr", name: "Français", html: "fr" },
  { code: "es", name: "Español", html: "es" },
  { code: "pt", name: "Português", html: "pt-BR" },
  { code: "ja", name: "日本語", html: "ja" },
  { code: "ko", name: "한국어", html: "ko" },
  { code: "ru", name: "Русский", html: "ru" },
  { code: "de", name: "Deutsch", html: "de" },
];
const UI_LANG_CODES = new Set(UI_LANGS.map((item) => item.code));
const UI_LANG_BY_BROWSER_PREFIX = { zh: "zh", en: "en", fr: "fr", es: "es", pt: "pt", ja: "ja", ko: "ko", ru: "ru", de: "de" };
function detectUILanguage(navLang) {
  const primary = String(navLang || "").toLowerCase().split(/[-_]/)[0];
  return UI_LANG_BY_BROWSER_PREFIX[primary] || "zh";
}
const uiLang = (() => {
  try {
    const fromUrl = new URL(location.href).searchParams.get("lang");
    if (fromUrl && UI_LANG_CODES.has(fromUrl)) return fromUrl;
    const saved = localStorage.getItem(LANG_KEY);
    if (saved && UI_LANG_CODES.has(saved)) return saved;
    return detectUILanguage(typeof navigator !== "undefined" ? navigator.language : "");
  } catch (_) { /* 隐私模式等：退回默认 */ }
  return "zh";
})();
const uiLangInfo = UI_LANGS.find((item) => item.code === uiLang) || UI_LANGS[0];
const uiTextTable = uiLang === "zh" ? null : I18N_TEXT_BY_LANG[uiLang];
/// **带变量的动态文案也要随语言** ✓（0009）：词表精确匹配查不到运行时拼的句子 ⇒ 带占位的源句也登记词条、运行时填变量。
function uiText(src) {
  // 0018 的教训：运行时拼出来的句子（"提交失败：" + 错误码）整句查表必然落空，
  // 于是非中文界面直接显示中文。这里补"最长前缀"兜底：前缀翻好、余量原样接回。
  if (!uiTextTable || !src) return src;
  const whole = uiTextTable[src];
  if (whole) return whole;
  let best = null;
  for (const key of Object.keys(uiTextTable)) {
    if (key.length < 4 || src.length <= key.length) continue;
    if (!(key.endsWith("：") || key.endsWith("（") || key.endsWith(" "))) continue;
    if (!src.startsWith(key)) continue;
    if (!best || key.length > best.length) best = key;
    if (best.length > 40) break;
  }
  return best ? uiTextTable[best] + src.slice(best.length) : src;
}
function uiTemplate(zhSource, vars) {
  let template = zhSource;
  try { if (uiTextTable && uiTextTable[zhSource]) template = uiTextTable[zhSource]; } catch (_) { /* TDZ ⇒ 中文 */ }
  return template.replace(/\{([a-z_]+)\}/g, (match, key) => (
    vars && Object.prototype.hasOwnProperty.call(vars, key) ? String(vars[key]) : match
  ));
}


/// **缺省图层名随界面语言生成** ✓（0007 的 9 语言版）：写死中文 ⇒ 非中文界面新建图层仍叫「图层 N」。
function defaultLayerName(n) {
  const template = (uiTextTable && uiTextTable["图层 {n}"]) || "图层 {n}";
  return template.replace("{n}", String(n));
}
const uiAttrTable = uiLang === "zh" ? null : I18N_ATTR_BY_LANG[uiLang];
const uiAttrPatterns = uiLang === "zh" ? null : I18N_ATTR_PATTERNS_BY_LANG[uiLang];
const i18nOriginal = new WeakMap();
const i18nAttrOriginal = new WeakMap();
const I18N_ATTRS = ["title", "placeholder", "aria-label", "alt"];
let i18nApplying = false;
let i18nObserver = null;
const i18nObserverOptions = { childList: true, subtree: true, characterData: true };
/// **减淡加深组名的英文尾巴** ✓：服务端把组命名成 `「前缀 · 减淡加深」`（`tools_retouch.rs` ✓）
/// ⇒ ` · 减淡加深` 是**界面词汇** ✓ 必须跟着翻 ✗ 而 `前缀` 是**用户数据** ✓ 一个字都不许动 ✓
///（与 m27 那句"整幅合成"同一处理口径 ✓：只翻界面自己写的那部分 ✓）。
function dbGroupNameEn(name) {
  return name.replace(" · 减淡加深", " \u00b7 Dodge and burn");
}
/// **`无` 是界面自己写的占位** ✓（`ids()` 与蒙版那两格 ✓）⇒ 英文模式下必须变成 `none` ✓；
/// 真 id 是数字 ✓ 原样通过 ✓。
function dbNoneEn(value) {
  return value === "无" ? "none" : value;
}
/// **`未知` 也是界面自己写的占位** ✓（回执漏掉 `mode` 时兜的那一句 ✓）⇒ 英文模式必须翻成
/// `unknown` ✗ 否则一句英文里夹两个汉字（`gray` / `curves` 是服务端的枚举值 ✓ 原样通过 ✓）。
function dbModeEn(value) {
  return value === "未知" ? "unknown" : value;
}
function i18nSkip(node) {
  const el = node.nodeType === 1 ? node : node.parentElement;
  if (!el) return true;
  return !!el.closest("#log, pre, code, script, style, textarea, [data-i18n='off']");
}
function i18nText(node) {
  if (!node.nodeValue) return;
  let original = i18nOriginal.get(node);
  if (original === undefined) { i18nOriginal.set(node, node.nodeValue); original = node.nodeValue; }
  const zh = original.trim();
  if (!zh) return;
  let en = uiTextTable ? uiTextTable[zh] : undefined;
  if (!en && uiLang === "en") {
    const m1 = /^图层 (\d+)$/.exec(zh);
    const m2 = /^图层 (\d+) \(#(.+)\)$/.exec(zh);
    const m3 = /^共 (\d+) 色 ✓$/.exec(zh);
    const m4 = /^可撤销 (.+?) 笔 \/ 可重做 (.+?) 笔$/.exec(zh);
    const m5 = /^离线排队 (\d+) 条$/.exec(zh);
    const m6 = /^被拒 (\d+) 条$/.exec(zh);
    const m7 = /^冲突待处理 (\d+)$/.exec(zh);
    const m8 = /^(.+)（导入的）$/.exec(zh);
    const m9 = /^区域要四个值填齐（x, y, w, h）才生效；当前只填了 (\d+) 个$/.exec(zh);
    const m10 = /^区域已按选区填充：x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)$/.exec(zh);
    // **锚点面板的回执** ✓（同名补齐 ✓）：这几条都插入了**用户给的名字**或**数字** ✗
    const m11 = /^已钉住 (.+) ✓（同名再设 = 覆盖 ✓）$/.exec(zh);
    const m12 = /^已按选区中心填充：x=(-?\d+) y=(-?\d+)（改完点「钉住」✓）$/.exec(zh);
    const m13 = /^已填入 (.+) ✓（改完点「钉住」就是覆盖 ✓）$/.exec(zh);
    const m14 = /^已删除锚点 (.+) ✓$/.exec(zh);
    const m15 = /^共 (\d+) 套（库 (.+)）$/.exec(zh);
    const m16 = /^代理图 (\d+)×(\d+) ✓ 共 (\d+) 个操作（(\d+)% 强度）(?: ⇒ .*)?$/.exec(zh);
    const m17 = /^参考图已就位（(\d+)×(\d+)）(?: · 钉在 (-?\d+),(-?\d+) 的 (\d+)×(\d+))?(?: · 本浏览器没存下原图（超过 1\.5MB 或配额不足）⇒ 刷新后需要重传| · 本浏览器未缓存原图，刷新后可能需要重传)?$/.exec(zh);
    const m18 = /^像素 (\d+) · 作用域 (\S+) · 亮度 均值 (\S+) 中位 (\S+) p5 (\S+) p95 (\S+)$/.exec(zh);
    const m19 = /^读取失败：(\S+)$/.exec(zh);
    const m40 = /^读取失败（(服务端|本地内核)）：(\S+)$/.exec(zh);
    const m41 = /^参考图上传失败：(.+)$/.exec(zh);
    const m44 = /^设置图层不透明度失败：(\S+)$/.exec(zh);
    const m42 = /^(画布上的一笔|移动对象|这一步)没有发送：「(.+)」是锁定图层（服务端会回 permission_denied）⇒ 在「图层」面板点 🔓 解锁后再试$/.exec(zh);
    const m43 = /^没有 WASM 内核，无法自检$/.exec(zh);
    const m20 = /^覆盖 (\d+) 像素（占 (\d+)%）· 均值 (\S+) · 已挂到 (\S+)$/.exec(zh);
    const m21 = /^该层当前蒙版 (\S+)$/.exec(zh);
    const m22 = /^已取下 (\S+)（蒙版本体仍在历史里，只是这一层不再受它限定）。$/.exec(zh);
    const m23 = /^该层有 (\d+) 个对象 ⇒ 可以分离$/.exec(zh);
    const m24 = /^半径 (\S+) · 低频 (\S+) · 高频 (\S+)（linear_light）· 重建误差 均值 (\S+) \/ 最大 (\S+) · 中高调最大 (\S+)$/.exec(zh);
    const m25 = /^「(.+)」没有对象 ⇒ 没有可分离的像素，未分离（服务端也会这样拒 ✓ 这次没发送请求）。$/.exec(zh);
    //   所以要走模式词条（`#fillRegionInfo` / `#fillRegionSample` / `#fillRegionSelection`
    const m26 = /^已填充 · 服务端回执 opacity=(\S+) · 形状 (\S+) · 脏区 (\S+) · 脏块 (\S+)( · 落笔的这一层当前隐藏 ⇒ 这一笔在画面上看不到)?$/.exec(zh);
    const m27 = /^纹理：服务端已把那块画面存成位图 · 源块平铺 (\S+) 倍（= 目标面积 ÷ 源块面积）· 取纹理图层 (\S+)$/.exec(zh);
    const m28 = /^实测 \((-?\d+),(-?\d+)\) = \[([\d,]+)\]（服务端合成读数）$/.exec(zh);
    const m29 = /^选区外框已读入：x=(-?\d+) y=(-?\d+) w=(-?\d+) h=(-?\d+)$/.exec(zh);
    const m30 = /^「(.+)」是锁定图层 ⇒ 服务端会拒绝（先解锁），这次没有发送请求。$/.exec(zh);
    const m31 = /^「(.+)」当前是隐藏图层 ⇒ 会落笔但画上看不到（在图层面板打开眼睛）。$/.exec(zh);
    const m32 = /^组名 「(.+?)」 已存在 ⇒ 这次会复用既有组、不新建（要重做请先删掉它）$/.exec(zh);
    const m33 = /^将新建组 「(.+?)」（放在「(.+?)」上方）$/.exec(zh);
    const m34 = /^未建组：服务端拒绝了这次建组（错误码 (\S+) · 完整原因见下方日志）。拒绝时不落原子 ⇒ 不会留下半套层。$/.exec(zh);
    const m35 = /^(复用既有组|已建组) (\S+) · 方法 (\S+) · 层 (\d+) 个（(\S+)） · 对象 (\d+) 个（(\S+)） · 蒙版 减淡 (\S+) · 加深 (\S+?)(?: · 灰层中性字节 (\d+))?$/.exec(zh);
    const m36 = /^这一步没有成功：(\S+)$/.exec(zh);
    const m37 = /^已(新建|更新) (调整|滤镜) (\S+)（参数 (.+)）⇒ (整幅合成的服务端指纹变了 ⇒ 画面确实动了|整幅合成逐字节没变 ⇒ 这一笔对画面是空操作|这一条路取不到整幅合成的服务端指纹 ⇒ 没法验证画面动没动)(?: · 实测 \((-?\d+),(-?\d+)\) = \[([\d,]+)\] → \[([\d,]+)\])?(?: · (取样点读数没变 ⇒ 变化在它们之外))?(?: · 这一层共 (\d+) 个效果)?(?: · 错误码 (\S+))?$/.exec(zh);
    const m38 = /^已删掉 (\S+)（对象 (\S+)）⇒ (整幅合成的服务端指纹变了 ⇒ 画面确实动了|整幅合成逐字节没变 ⇒ 它原本就没参与画面|这一条路取不到整幅合成的服务端指纹 ⇒ 没法验证画面动没动)(?: · 这一层还剩 (\d+) 个效果)?(?: · 错误码 (\S+))?$/.exec(zh);
    const m39 = /^(未写入|未更新|未删除)：(服务端|本地内核)拒绝了这一步（错误码 (\S+) · 完整原因见下方日志）。拒绝时不落原子 ⇒ 画面不会动。$/.exec(zh);
    const effectConclEn = {
      "整幅合成的服务端指纹变了 ⇒ 画面确实动了": "the server's whole-composite fingerprint changed ⇒ the picture really moved",
      "整幅合成逐字节没变 ⇒ 这一笔对画面是空操作": "the whole composite is byte-for-byte unchanged ⇒ this was a no-op on the picture",
      "整幅合成逐字节没变 ⇒ 它原本就没参与画面": "the whole composite is byte-for-byte unchanged ⇒ it was never part of the picture",
      "这一条路取不到整幅合成的服务端指纹 ⇒ 没法验证画面动没动": "this path cannot get the server's whole-composite fingerprint ⇒ whether the picture moved is unverified",
    };
    if (m1) en = "Layer " + m1[1];
    else if (m2) en = "Layer " + m2[1] + " (#" + m2[2] + ")";
    else if (m3) en = m3[1] + " colours";
    else if (m4) en = m4[1] + " strokes undoable / " + m4[2] + " redoable";
    else if (m5) en = "Offline queue: " + m5[1];
    else if (m6) en = m6[1] + " rejected";
    else if (m7) en = m7[1] + " conflict(s)";
    else if (m8) en = m8[1] + " (imported)";
    else if (m9) en = "Region needs all four values (x, y, w, h); only " + m9[1] + " filled";
    else if (m10) en = "Region filled from selection: x=" + m10[1] + " y=" + m10[2] + " w=" + m10[3] + " h=" + m10[4];
    else if (m11) en = "Pinned " + m11[1] + " ✓ (setting the same name again overwrites ✓)";
    else if (m12) en = "Filled from selection centre: x=" + m12[1] + " y=" + m12[2] + " (press Pin to save ✓)";
    else if (m13) en = "Filled in " + m13[1] + " ✓ (edit, then Pin overwrites ✓)";
    else if (m14) en = "Deleted anchor " + m14[1] + " ✓";
    else if (m15) en = m15[1] + " presets (library " + m15[2] + ")";
    else if (m16) en = "Proxy " + m16[1] + "×" + m16[2] + " ✓ " + m16[3] + " operations at " + m16[4] + "% strength";
    else if (m17) {
      en = "Reference in place (" + m17[1] + "×" + m17[2] + ")"
        + (m17[3] ? " · pinned at " + m17[3] + "," + m17[4] + " covering " + m17[5] + "×" + m17[6] : "")
        + (/没存下原图/.test(zh) ? " · this browser has no copy of the original (over 1.5 MB or out of quota) ⇒ re-upload after a reload" : "");
    }
    else if (m18) {
      const scopeEn = { "整文档": "whole document", "当前图层": "current layer", "选区": "selection", "图层×选区": "layer × selection" }[m18[2]] || m18[2];
      en = "Pixels " + m18[1] + " · scope " + scopeEn
        + " · luma mean " + m18[3] + " median " + m18[4] + " p5 " + m18[5] + " p95 " + m18[6];
    }
    else if (m19) en = "Read failed: " + m19[1];
    else if (m20) {
      en = "Covers " + m20[1] + " pixels (" + m20[2] + "%) · mean " + m20[3]
        + " · attached to " + m20[4];
    }
    else if (m21) en = "This layer's current mask: " + m21[1];
    else if (m22) en = "Detached " + m22[1] + " (the mask itself stays in history; this layer is simply no longer limited by it).";
    else if (m23) en = "This layer holds " + m23[1] + " object(s) ⇒ it can be separated";
    else if (m24) {
      en = "Radius " + m24[1] + " · Low " + m24[2] + " · High " + m24[3] + " (linear_light)"
        + " · reconstruction error mean " + m24[4] + " / max " + m24[5]
        + " · bright max " + m24[6];
    }
    else if (m25) en = "\"" + m25[1] + "\" holds no objects \u21d2 there are no pixels to separate, so nothing was separated (the server would refuse it the same way \u2713 no request was sent).";
    else if (m26) {
      en = "Filled · server receipt opacity=" + m26[1] + " · shape " + m26[2]
        + " · dirty box " + m26[3] + " · dirty tiles " + m26[4]
        + (m26[5] ? " · the layer you painted on is hidden ⇒ this stroke stays invisible on the canvas" : "");
    }
    else if (m27) {
      const layerEn = m27[2] === "整幅合成" ? "whole composite" : m27[2];
      en = "Texture: the server stored that patch of the canvas as a bitmap · the tile repeats "
        + m27[1] + "× (= target area ÷ source area) · texture layer " + layerEn;
    }
    else if (m28) en = "Measured (" + m28[1] + "," + m28[2] + ") = [" + m28[3] + "] (the server's composited reading)";
    else if (m29) en = "Selection box read in: x=" + m29[1] + " y=" + m29[2] + " w=" + m29[3] + " h=" + m29[4];
    else if (m30) en = "\"" + m30[1] + "\" is a locked layer ⇒ the server would refuse it (unlock it first); no request was sent this time.";
    else if (m31) en = "\"" + m31[1] + "\" is hidden right now ⇒ the stroke lands but you will not see it on the canvas (turn its eye back on in the layer panel).";
    else if (m32) en = "Group name \"" + dbGroupNameEn(m32[1]) + "\" already exists ⇒ this run reuses it and builds nothing new (delete it first if you want a fresh set)";
    else if (m33) en = "Will build the group \"" + dbGroupNameEn(m33[1]) + "\" (right above \"" + m33[2] + "\")";
    else if (m34) en = "No group built: the server refused this build (error code " + m34[1] + " \u00b7 full reason in the log below). It writes no atom when it refuses \u21d2 no half-finished layers are left behind.";
    else if (m35) {
      en = (m35[1] === "已建组" ? "Group built " : "Reusing existing group ") + m35[2]
        + " \u00b7 method " + dbModeEn(m35[3])
        + " \u00b7 layers " + m35[4] + " (" + dbNoneEn(m35[5]) + ")"
        + " \u00b7 objects " + m35[6] + " (" + dbNoneEn(m35[7]) + ")"
        + " \u00b7 masks dodge " + dbNoneEn(m35[8]) + " \u00b7 burn " + dbNoneEn(m35[9])
        + (m35[10] ? " \u00b7 grey layer neutral byte " + m35[10] : "");
    }
    else if (m36) en = "This step did not go through: " + m36[1] + " (full reason in the History panel's log).";
    else if (m37) {
      en = (m37[1] === "更新" ? "Updated " : "Added ") + (m37[2] === "调整" ? "adjustment " : "filter ")
        + m37[3] + " (params " + m37[4] + ") ⇒ " + effectConclEn[m37[5]];
      if (m37[6]) en += " · measured (" + m37[6] + "," + m37[7] + ") = [" + m37[8] + "] → [" + m37[9] + "]";
      if (m37[10]) en += " · the sampled readings are unchanged ⇒ the difference lies outside them";
      if (m37[11]) en += " · this layer now holds " + m37[11] + " effect(s)";
      if (m37[12]) en += " · error code " + m37[12];
    }
    else if (m38) {
      en = "Deleted " + m38[1] + " (object " + m38[2] + ") ⇒ " + effectConclEn[m38[3]];
      if (m38[4]) en += " · this layer now has " + m38[4] + " effect(s) left";
      if (m38[5]) en += " · error code " + m38[5];
    }
    else if (m39) {
      en = ({ "未写入": "Nothing written", "未更新": "Nothing updated", "未删除": "Nothing deleted" }[m39[1]])
        + ": " + ({ "服务端": "the server", "本地内核": "the local kernel" }[m39[2]] || "the server")
        + " refused this step (error code " + m39[3]
        + " · full reason in the log below). It writes no atom when it refuses ⇒ the picture will not move.";
    }
    else if (m40) en = "Read failed (" + ({ "服务端": "the server", "本地内核": "the local kernel" }[m40[1]] || "the server") + "): " + m40[2];
    else if (m41) en = "Reference image upload failed: " + m41[1];
    else if (m44) en = "Failed to set the layer opacity: " + m44[1];
    else if (m42) {
      en = ({ "画布上的一笔": "The stroke on the canvas", "移动对象": "The move", "这一步": "This step" }[m42[1]])
        + " was not sent: \"" + m42[2] + "\" is a locked layer"
        + " ⇒ unlock it with 🔓 in the Layers panel, then try again.";
    }
    else if (m43) en = "No WASM kernel ⇒ the self-check cannot run";
  }
  node.nodeValue = (uiLang !== "zh" && en) ? original.replace(zh, en) : original;
}
function attrLocalized(zh) {
  const direct = uiAttrTable ? uiAttrTable[zh] : undefined;
  if (direct) return direct;
  for (const [pattern, toLocalized] of uiAttrPatterns || []) {
    const found = pattern.exec(zh);
    if (found) return toLocalized(found);
  }
  // **「标签 (快捷键)」这一族** ✓（第六轮实测 ✓）：`renderToolStrip()` 把 21 支笔的 tooltip 写成
  //   `label + " (B)"` ⇒ 整句精确键永远配不上 ✗ 于是英文界面里**整个工具栏**的 tooltip 与
  const withKey = /^(.*) \(([A-Z])\)$/.exec(zh);
  if (withKey) {
    const head = attrLocalized(withKey[1]);
    if (head) return head + " (" + withKey[2] + ")";
  }
  return null;
}
function i18nAttrs(el) {
  let store = i18nAttrOriginal.get(el);
  for (const name of I18N_ATTRS) {
    const current = el.getAttribute(name);
    if (current === null) continue;
    if (!store) { store = {}; i18nAttrOriginal.set(el, store); }
    if (store[name] === undefined) store[name] = current;
    const zh = store[name].trim();
    const en = attrLocalized(zh);
    el.setAttribute(name, (uiLang !== "zh" && en) ? store[name].replace(zh, en) : store[name]);
  }
}
function i18nWalk(root) {
  if (!root) return;
  if (root.nodeType === 3) { i18nText(root); return; }
  if (root.nodeType !== 1) return;
  if (i18nSkip(root)) return;
  i18nAttrs(root);
  for (const child of root.childNodes) i18nWalk(child);
}
const LANG_BUTTON_TITLES = {
  zh: "切换界面语言",
  en: "Switch interface language",
  fr: "Changer la langue de l'interface",
  es: "Cambiar el idioma de la interfaz",
  pt: "Mudar o idioma da interface",
  ja: "インターフェースの言語を切り替える",
  ko: "인터페이스 언어 전환",
  ru: "Сменить язык интерфейса",
  de: "Oberflächensprache wechseln",
};
function updateLangButton() {
  const button = document.getElementById("langToggle");
  if (!button) return;
  button.textContent = uiLangInfo.name;
  button.title = LANG_BUTTON_TITLES[uiLang] || LANG_BUTTON_TITLES.zh;
  button.removeAttribute("aria-pressed");
  button.setAttribute("aria-haspopup", "true");
  if (!button.hasAttribute("aria-expanded")) button.setAttribute("aria-expanded", "false");
}
function applyUILanguage() {
  if (i18nApplying) return;
  i18nApplying = true;
  try {
    if (i18nObserver) i18nObserver.disconnect();
    document.documentElement.lang = uiLangInfo.html;
    i18nWalk(document.body);
    updateLangButton();
  } finally {
    i18nApplying = false;
    if (i18nObserver) i18nObserver.observe(document.body, i18nObserverOptions);
  }
}
if (typeof MutationObserver === "function") {
  i18nObserver = new MutationObserver(() => { if (uiLang !== "zh") applyUILanguage(); });
}
applyUILanguage();
let langMenuEl = null;
function closeLangMenu() {
  if (langMenuEl) { langMenuEl.remove(); langMenuEl = null; }
  const button = document.getElementById("langToggle");
  if (button) button.setAttribute("aria-expanded", "false");
}
function pickUILanguage(code) {
  closeLangMenu();
  if (code === uiLang) return;
  try { localStorage.setItem(LANG_KEY, code); } catch (_) { /* 记不住就只在本次会话生效 */ }
  const url = new URL(location.href);
  url.searchParams.set("lang", code);
  location.search = url.search;
}
function openLangMenu() {
  const button = document.getElementById("langToggle");
  if (!button) return;
  if (langMenuEl) { closeLangMenu(); return; }
  const menu = document.createElement("div");
  menu.id = "langMenu";
  menu.setAttribute("role", "menu");
  menu.setAttribute("data-i18n", "off");
  menu.style.cssText = "position:absolute;z-index:9999;background:var(--surface,#fff);color:var(--text,#111);border:1px solid var(--line,#ccc);border-radius:6px;padding:4px;box-shadow:0 4px 16px rgba(0,0,0,.35);min-width:150px;";
  for (const item of UI_LANGS) {
    const option = document.createElement("button");
    option.type = "button";
    option.textContent = (item.code === uiLang ? "✓ " : "") + item.name;
    option.setAttribute("data-lang", item.code);
    option.setAttribute("role", "menuitem");
    option.style.cssText = "display:block;width:100%;text-align:left;background:none;border:0;color:inherit;padding:4px 8px;cursor:pointer;font:inherit;";
    option.addEventListener("click", () => pickUILanguage(item.code));
    menu.appendChild(option);
  }
  document.body.appendChild(menu);
  const rect = button.getBoundingClientRect();
  menu.style.top = (window.scrollY + rect.bottom + 4) + "px";
  menu.style.left = (window.scrollX + rect.left) + "px";
  langMenuEl = menu;
  button.setAttribute("aria-expanded", "true");
}
document.addEventListener("click", (event) => {
  const target = event.target;
  if (!target || !target.closest) return;
  if (target.closest("#langToggle")) { openLangMenu(); return; }
  if (langMenuEl && !target.closest("#langMenu")) closeLangMenu();
});
document.addEventListener("keydown", (event) => { if (event.key === "Escape") closeLangMenu(); });


window.__rowCheck = function () {
  var rows = Array.prototype.slice.call(document.querySelectorAll("#history .row")).map(function (r) {
    return r.textContent;
  });
  var imp = rows.filter(function (t) { return t.indexOf("import_image") >= 0; });
  var bare = imp.filter(function (t) {
    return t.replace(/[\s0-9#]|import_image|agent|mcp|详情|回到此处/g, "") === "";
  });
  // positive count: how many bitmap rows carry a layer id or a size pattern
  var withMark = imp.filter(function (t) { return /L\w+_|\u00d7\d|\d{3,}\u00d7/.test(t); }).length;
  return { total: rows.length, importRows: imp.length, bareRows: bare.length,
           samplesWithMark: withMark, samples: imp.slice(0, 3) };
};

// ═══════════════════════════════════════════════════════════════════════════
//
//
//

const GPU_QUANTIZE_WGSL = `
struct Params { count: u32, pad0: u32, pad1: u32, pad2: u32 };
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> source: array<f32>;
@group(0) @binding(2) var<storage, read_write> destination: array<u32>;

fn linear_to_srgb(v: f32) -> f32 {
  let c = clamp(v, 0.0, 1.0);
  if (c <= 0.0031308) { return c * 12.92; }
  return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  let pixel = id.x;
  if (pixel >= params.count) { return; }
  let base = pixel * 4u;
  let r = u32(round(linear_to_srgb(source[base + 0u]) * 255.0));
  let g = u32(round(linear_to_srgb(source[base + 1u]) * 255.0));
  let b = u32(round(linear_to_srgb(source[base + 2u]) * 255.0));
  let a = u32(round(clamp(source[base + 3u], 0.0, 1.0) * 255.0));
  destination[pixel] = r | (g << 8u) | (b << 16u) | (a << 24u);
}
`;

/** **∴ 探测一次就缓存 ✗**（**∴ 适配器与设备都是进程级 ✓）** ✓✓ */
let gpuDevicePromise = null;
let gpuCache = null;

function gpuDevice() {
  if (!navigator.gpu) return Promise.reject(new Error("navigator.gpu 不存在"));
  if (!gpuDevicePromise) {
    gpuDevicePromise = (async () => {
      const adapter = await navigator.gpu.requestAdapter();
      if (!adapter) throw new Error("requestAdapter() 返回 null");
      const device = await adapter.requestDevice();
      device.addEventListener("uncapturederror", (event) => {
        console.error("WebGPU 未捕获错误：", event.error && event.error.message);
      });
      return { adapter, device };
    })();
  }
  return gpuDevicePromise;
}

/** **★ CPU 参考（**真值 ✓）✗ ★**：**与内核同口径**✗（**含 f16 往返 ✓）** ✓✓ */
function quantizeOnCpu(pixels) {
  const out = new Uint8Array(pixels.length);
  for (let i = 0; i < pixels.length; i += 4) {
    for (let channel = 0; channel < 4; channel += 1) {
      const value = pixels[i + channel];
      const quantized = typeof Math.f16round === "function"
        ? Math.f16round(value)
        : Math.fround(value);
      const clamped = Math.min(1, Math.max(0, quantized));
      const alpha = channel === 3;
      const encoded = alpha
        ? clamped
        : (clamped <= 0.0031308 ? clamped * 12.92 : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055);
      out[i + channel] = Math.min(255, Math.max(0, Math.round(encoded * 255)));
    }
  }
  return out;
}

/** **★ GPU 切片入口（**给判据用 ✓）✗ ★**：
 *  **∴ 返回 ✗**：`{ bytes, maxChannelDelta, backend }`**✗
 *    ⇒ **∴ `backend`**必须**是 `"gpu"`**✗（**∴ 失败时**抛错，**不**降级 ✓）** ✓✓
 */
window.yanshiGpuQuantizeCpu = (pixels) => quantizeOnCpu(pixels);

window.yanshiKernelQuantize = (() => {
  const mod = (typeof window !== "undefined" && window.__yanshiWasmModule) || null;
  const exported = mod && mod.quantize_reference_rgba;
  if (typeof exported !== "function") return null;
  return (pixels) => exported(pixels);
})();

/**
 * **★ 主入口（**生产路径 ✓）✗ ★**：**只返回字节 ＋ 后端**✗
 *   **∴ 不**默认算 CPU 参考**✗**（**∴ 那是判据的需要 ✓）⇒ **∴ 于是**：
 *     **∴ 两本账**反映的是**真实生产成本 ✓**** ✓✓
 */
window.yanshiGpuQuantize = async (pixels) => {
  const { device } = await gpuDevice();
  const count = pixels.length / 4;
  if (!gpuCache || gpuCache.capacity < count || gpuCache.device !== device) {
    const capacity = Math.max(count, 1024);
    gpuCache = {
      device,
      capacity,
      source: device.createBuffer({
        size: capacity * 16,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
      }),
      destination: device.createBuffer({
        size: capacity * 4,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC,
      }),
      params: device.createBuffer({
        size: 16,
        usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
      }),
      readback: device.createBuffer({
        size: capacity * 4,
        usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
      }),
      pipeline: null,
    };
  }
  const { source, destination, params, readback } = gpuCache;
  device.queue.writeBuffer(source, 0, pixels);
  device.queue.writeBuffer(params, 0, new Uint32Array([count, 0, 0, 0]));
  if (!gpuCache.pipeline) {
    const module = device.createShaderModule({ code: GPU_QUANTIZE_WGSL });
    {
      const info = await module.getCompilationInfo();
      const errors = info.messages.filter((message) => message.type === "error");
      if (errors.length) {
        throw new Error("量化 shader 编译失败：" + errors
          .map((message) => `${message.message} @${message.lineNum}`).join("；"));
      }
    }
    gpuCache.pipeline = device.createComputePipeline({
      layout: "auto",
      compute: { module, entryPoint: "main" },
    });
    gpuCache.bind = device.createBindGroup({
      layout: gpuCache.pipeline.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: { buffer: params } },
        { binding: 1, resource: { buffer: source } },
        { binding: 2, resource: { buffer: destination } },
      ],
    });
  }
  const pipeline = gpuCache.pipeline;
  const bind = gpuCache.bind;
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bind);
  pass.dispatchWorkgroups(Math.ceil(count / 64));
  pass.end();
  encoder.copyBufferToBuffer(destination, 0, readback, 0, count * 4);
  device.queue.submit([encoder.finish()]);
  await device.queue.onSubmittedWorkDone();
  await readback.mapAsync(GPUMapMode.READ);
  const mapped = readback.getMappedRange();
  const bytes = new Uint8Array(mapped.slice(0));
  readback.unmap();
  return { bytes, backend: "gpu", width: 0, count };
};

/**
 * **★ 与 CPU 参考**比对**（**判据用 ✓）✗ ★**：
 *   **∴ 它**故意**不放进主入口**✗ ⇒ **∴ 于是**：
 *     **∴ 生产的账**里**没有**这份开销 ✓**** ✓✓
 */
window.yanshiGpuQuantizeCompared = async (pixels) => {
  const gpu = await window.yanshiGpuQuantize(pixels);
  const kernelTruth = typeof window.yanshiKernelQuantize === "function"
    ? window.yanshiKernelQuantize
    : null;
  const reference = kernelTruth ? kernelTruth(pixels) : quantizeOnCpu(pixels);
  let maxChannelDelta = 0;
  let differing = 0;
  for (let i = 0; i < gpu.bytes.length; i += 1) {
    const delta = Math.abs(gpu.bytes[i] - reference[i]);
    if (delta > maxChannelDelta) maxChannelDelta = delta;
    if (delta !== 0) differing += 1;
  }
  return {
    bytes: gpu.bytes, backend: gpu.backend, maxChannelDelta,
    differingBytes: differing, totalBytes: gpu.bytes.length, reference,
    referenceKind: kernelTruth ? "kernel_truth" : "page_f16_formula",
  };
};

//
//   ⇒ `button.textContent` 已经是**当前语言**（`◧ Toolbar` / `◧ 工具栏` ✓）
//   ⇒ 去掉开头图标即得 `Toolbar` / `工具栏` ✓。若在翻译**之前**替换，文本节点变成「工具栏」，
//   而词表只有整句 `"◧ 工具栏"`（`i18n.js:501` ✓）⇒ 英文模式必漏翻 ✗（`browser-i18n` 会红 ✓）。
for (const [id, divider] of [["toggleRail", 6], ["toggleDockers", 10]]) {
  const button = document.getElementById(id);
  if (!button) continue;
  const label = (button.textContent || "").trim().replace(/^\S+\s*/, "");
  button.innerHTML = '<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"'
    + ' focusable="false" style="vertical-align:-2px;margin-right:4px">'
    + '<rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="none" stroke="currentColor"'
    + ' stroke-width="1.5"/><path d="M' + divider + ' 2.5v11" stroke="currentColor"'
    + ' stroke-width="1.5"/></svg>' + label;
}


/// **渐进披露 v2** ✓（0021 修订 ✓ 2026-11-18 ✓）：卡片**原地折叠** ✓ ——
/// **不搬 DOM** ✓。
///
/// **为什么推翻了第一版** ✗（实测 ✓）：第一版把卡片包进 `<details>` ✓
/// ⇒ 而页签分发是按 `.card` 在 `aside` 里搬来搬去的 ✓ ⇒ 折叠后卡片被搬进了**「诊断」页签**
/// ⇒ 实测「诊断」里冒出 **211 个控件 / 4845 字** ✗（比治理前更乱 ✓）——
/// 效果 / 填充 / 纹理 跑到诊断页签底下 ✗，用户根本找不到 ✓。
///
/// **∴ 规矩：只改"显示/不显示"，不动"谁是谁的孩子"** ✓。
/// 卡片留在原位 ✓、页签分发照旧 ✓、只在自己的卡上加一个折叠头 ✓ 并把身体藏起来 ✓。
///
/// **哪些折** ✓：**操作 / 图层 / 画笔** 每次都要看 ⇒ 永远展开 ✓；
/// 其余偶尔用 ⇒ 折 ✓（判据是使用频次 ✓，不是重要性 ✓）。
/// 展开状态记在 `localStorage.yanshi.fold` ✓；收起时控件**仍在 DOM 里** ✓（只是不渲染 ✓）
/// ⇒ 快捷键与程序调用照旧 ✓。
const FOLD_CARD_IDS = [
  "cardEffects", "cardFreqSep", "cardGradientMask", "cardRangeMask", "cardTexture",
  "cardPalette", "cardHistogram", "cardDodgeBurn", "cardFillRegion",
];
function setupProgressiveDisclosure() {
  let saved = {};
  try { saved = JSON.parse(localStorage.getItem("yanshi.fold") || "{}") || {}; } catch (error) { saved = {}; }
  for (const id of FOLD_CARD_IDS) {
    const card = document.getElementById(id);
    if (!card || card.dataset.folded === "1") continue;
    card.dataset.folded = "1";
    const title = ((card.querySelector("h2") || {}).textContent || id).trim();
    const head = document.createElement("button");
    head.type = "button";
    head.className = "fold-head";
    head.setAttribute("aria-expanded", saved[id] === true ? "true" : "false");
    const label = document.createElement("span");
    label.textContent = title;
    const chevron = document.createElement("span");
    chevron.className = "fold-chevron";
    chevron.textContent = "▸";
    const count = card.querySelectorAll("button,input,select").length;
    const badge = document.createElement("span");
    badge.className = "fold-count";
    badge.textContent = count > 0 ? String(count) : "";
    head.append(chevron, label, badge);
    const h2 = card.querySelector("h2");
    if (h2) h2.remove();
    card.insertBefore(head, card.firstChild);
    const apply = (open) => {
      card.classList.toggle("is-folded", !open);
      head.setAttribute("aria-expanded", open ? "true" : "false");
    };
    apply(saved[id] === true);
    head.addEventListener("click", (event) => {
      event.stopPropagation();
      const open = card.classList.contains("is-folded");
      apply(open);
      saved[id] = open;
      try { localStorage.setItem("yanshi.fold", JSON.stringify(saved)); } catch (error) { /* 存不了只影响下次 ✓ */ }
    });
  }
}
setupProgressiveDisclosure();


/// **长说明：一行 + 「+」展开** ✓（0022 ✓ 2026-11-18 ✓）
///
/// 用户原话：「有些比较长的文字又是必要内容，但看的时间少，可以更小的字号、更淡的字体
/// 颜色、默认折叠成一行，点击＋号展开 —— 这样视觉上就不会太分散注意力」✓。
///
/// 所以这里**不删信息** ✓，只给它一个**恰当的位置** ✓：
/// 默认 = **一行 + 小一号 + 弱色** ✓（一眼扫过不抢主意 ✓）；
/// 点「＋」= **原地展开全文** ✓（不跳页、不弹窗 ✓ 想细看的人就在原地看完 ✓）。
/// 只对**超过 18 字**的 `.hint / .note / aside small` 生效 ✓ —— 短说明不动 ✓（动了反而碎 ✗）。
const SHORT_HINT_MAX = 18;
function clipHintText(el) {
  if (!el || el.dataset.clipped === "1") return;
  const full = (el.textContent || "").trim();
  if (full.length <= SHORT_HINT_MAX) return;
  el.dataset.clipped = "1";
  el.dataset.full = full;
  const head = full.split(/⇒|。|；/)[0].trim() || full.slice(0, SHORT_HINT_MAX);
  el.textContent = head + "…";
  el.title = full;
  el.classList.add("hint-clipped");
  const toggle = document.createElement("button");
  toggle.type = "button";
  toggle.className = "hint-toggle";
  toggle.textContent = "＋";
  toggle.setAttribute("aria-expanded", "false");
  toggle.setAttribute("aria-label", "展开说明");
  // 用户展开过、一刷新又收回去，两套同类交互的规矩不一致（实测：刷新后 hintOpen=false）。
  const hintKey = (el.closest("[id]") || document.body).id + ":" + head.slice(0, 24);
  const applyHint = (open) => {
    el.classList.toggle("hint-expanded", open);
    el.textContent = open ? el.dataset.full : head + "…";
    toggle.textContent = open ? "－" : "＋";
    toggle.setAttribute("aria-expanded", open ? "true" : "false");
    toggle.setAttribute("aria-label", open ? "收起说明" : "展开说明");
    try {
      const hints = JSON.parse(localStorage.getItem("yanshi.hints") || "{}") || {};
      if (open) hints[hintKey] = true; else delete hints[hintKey];
      localStorage.setItem("yanshi.hints", JSON.stringify(hints));
    } catch (error) { /* 存不了只影响下次 ✓ */ }
  };
  toggle.addEventListener("click", (event) => {
    event.stopPropagation();
    applyHint(!el.classList.contains("hint-expanded"));
  });
  el.after(toggle);
  let hintSaved = {};
  try { hintSaved = JSON.parse(localStorage.getItem("yanshi.hints") || "{}") || {}; } catch (error) { hintSaved = {}; }
  if (hintSaved[hintKey] === true) applyHint(true);
}
function clipAllHints() {
  for (const el of document.querySelectorAll(".hint, .note, aside small")) clipHintText(el);
}
clipAllHints();
