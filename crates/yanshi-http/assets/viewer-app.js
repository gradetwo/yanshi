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

const blobUrl = (hash) => api("/api/blob/" + hash);
let needsServerPixels = false;
let serverBlitForceBlank = false;
let heavyDocument = false;

const SERVER_RENDER_KEY = "yanshi.serverRender";
let localKernelUnusable = false;
const serverRenderPreferred = () => {
  const localOnly = typeof window !== "undefined" && window.__pwaLocalOnly === true;
  if (localOnly) return false;
  if (localKernelUnusable) return true;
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
    localCalls: 0, serverCalls: 0,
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
const DEBUG = params.get("debug") === "1";
function pushBlitLog(entry) {
  if (!DEBUG) return;
  const arr = (window.yanshiStats.blitLog = window.yanshiStats.blitLog || []);
  arr.push(entry);
  if (arr.length > 40) arr.splice(0, arr.length - 40);
}
const state = {
  docId: params.get("doc") || "default",
  token: params.get("token") || "",
  tool: "brush",
  layerId: null,
  undoStack: [],
  redoStack: [],
  socket: null,
  docSize: { w: 1024, h: 1024 },
  viewport: { x: 0, y: 0, w: 1024, h: 1024 },
  zoom: 1,
  sourcePoint: null,
  selectedObject: null,
  lastOfflineReport: 0,
  outboxOffline: null,
  outboxRefused: 0,
  textureLayerId: null,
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
const preview = new Image();

const LOCAL_DB = "yanshi-local-v1";
const LOCAL_STORE = "blobs";
const LOCAL_JSON_STORE = "json";
const OUTBOX_STORE = "outbox";
const OUTBOX_DB_VERSION = 3;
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
const LOCAL_JSON = ["/api/tools/get_document", "/api/tools/list_layers", "/api/atoms", "/api/effects"];
const LOCAL_READ_TOOLS = [__READ_TOOLS__];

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
const OUTBOX_MAX_ENTRIES = 200;
const OUTBOX_MAX_BYTES = 4 * 1024 * 1024;
const OUTBOX_FETCH_TIMEOUT_MS = 8000;
let outboxPendingCount = 0;
let outboxFlushing = null;
let outboxFlushTimer = null;

function outboxTextBytes(text) {
  try { return new TextEncoder().encode(text).length; } catch (error) { return text.length; }
}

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

async function outboxAll() {
  try {
    const rows = await localWithStore("readonly", (store) => store.getAll(), OUTBOX_STORE);
    return rows || [];
  } catch (error) {
    return [];
  }
}
async function outboxDelete(seq) {
  try {
    await localWithStore("readwrite", (store) => store.delete(seq), OUTBOX_STORE);
    return true;
  } catch (error) {
    console.warn("[yanshi] 离线队列删除失败：", error);
    return false;
  }
}
async function outboxPut(row) {
  try {
    await localWithStore("readwrite", (store) => store.put(row), OUTBOX_STORE);
    return true;
  } catch (error) {
    console.warn("[yanshi] 离线队列更新失败：", error);
    return false;
  }
}

function outboxDescribe(row) {
  if (!row) return "?";
  if (row.kind === "atom") return "原子 " + String((row.atom && row.atom.kind) || "?");
  return "工具 " + String(row.tool || "?");
}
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

function outboxNoteNetwork(ok) {
  state.outboxOffline = !ok;
  if (ok) {
    state.outboxRefused = 0;
    if (outboxPendingCount > 0) scheduleOutboxFlush(0);
  }
}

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

async function outboxProbeHead(doc, token) {
  const url = "/api/atoms?doc=" + encodeURIComponent(doc) + "&token=" + encodeURIComponent(token) +
    "&since=999999999&limit=1";
  const response = await outboxFetchBounded(url, undefined, 5000);
  if (!response || !response.ok) throw new Error("HTTP " + (response ? response.status : "?"));
  const value = await response.json();
  if (!value || !value.ok) throw new Error((value && value.error_code) || "HEAD 探测失败");
  return Number(value.head_seq || 0);
}

async function outboxReplayOne(row) {
  const targetDoc = row.doc || state.docId;
  const targetToken = row.token || state.token || "";
  const pathBase = row.kind === "atom" ? "/api/atoms" : ("/api/tools/" + row.tool);
  const url = pathBase + "?doc=" + encodeURIComponent(targetDoc) +
    (targetToken ? "&token=" + encodeURIComponent(targetToken) : "");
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
  if (value.ok) return { ack: true, value: value };
  return { error: (value.error_code || "unknown") + " " + ((value.context && value.context.detail) || "") };
}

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
    let currentHead = head;
    for (let idx = 0; idx < rows.length; idx += 1) {
      const row = rows[idx];
      const outcome = await outboxReplayOne(row);
      if (outcome.ack) {
        await outboxDelete(row.seq);
        replayed += 1;
        const ackHead = Number((outcome.value && (outcome.value.head_seq ?? outcome.value.seq)) || 0);
        currentHead = ackHead > currentHead ? ackHead : (currentHead + 1);
        for (let j = idx + 1; j < rows.length; j += 1) {
          rows[j].base_head = currentHead;
          await outboxPut(rows[j]);
        }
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

function scheduleOutboxFlush(delay) {
  if (outboxFlushTimer) return;
  outboxFlushTimer = setTimeout(() => {
    outboxFlushTimer = null;
    void flushOutbox();
  }, typeof delay === "number" && delay >= 0 ? delay : 300);
}

async function outboxDiscardDoc(doc) {
  const rows = (await outboxAll()).filter((row) => row.doc === doc);
  for (const row of rows) await outboxDelete(row.seq);
  state.outboxRefused = 0;
  log("已放弃 " + rows.length + " 条未补交的改动（用户确认）", "#c93");
  await refreshOutboxBadge();
  return rows.length;
}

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

function sizeBoards(width, height) {
    pushBlitLog({
      reason: "enter sizeBoards", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
  const changed = board.width !== width || board.height !== height;
  if (changed) {
    window.yanshiStats.sizeBoardClears = (window.yanshiStats.sizeBoardClears || 0) + 1;
    window.yanshiStats.lastSizeBoardClear = { at: Math.round(performance.now()),
      from: [board.width, board.height], to: [width, height] };
    board.width = width;   // reset of the backing store follows
    board.height = height;
    pushBlitLog({
      reason: "assign board size", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    overlay.width = width;
    overlay.height = height;
    kernel.width = width;
    kernel.height = height;
    const background = state.backgroundCss || "#ffffff";
    ctx.fillStyle = background;
    ctx.fillRect(0, 0, width, height);
    pushBlitLog({
      reason: "clear ctx.fillRect", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    octx.clearRect(0, 0, width, height);
    pushBlitLog({
      reason: "clear octx.clearRect", area: -1, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
    pushBlitLog({
      reason: "erase sizeBoards " + width + "x" + height, area: width * height,
      at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
    });
  }
  state.viewport.w = width;
  state.viewport.h = height;
  applyDisplaySize();
  syncOverlayGeometry();
}

function applyDisplaySize() {
  const available = availableArea();
  const scale = state.displayScale || 1;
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

function availableArea() {
  const main = document.querySelector("main");
  const aside = document.querySelector("aside");
  const styles = main ? getComputedStyle(main) : null;
  const gap = styles ? parseFloat(styles.columnGap || "12") : 12;
  const padding = styles ? parseFloat(styles.paddingLeft || "12") * 2 : 24;
  const asideWidth = aside ? aside.getBoundingClientRect().width : 320;
  const width = (main ? main.clientWidth : window.innerWidth) - asideWidth - gap - padding;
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

function clampViewport(center) {
  const { w: docW, h: docH } = state.docSize;
  const available = availableArea();
  const fit = Math.min(available.w / docW, available.h / docH);
  state.displayScale = fit * state.zoom;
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

function clampViewportAt(docPoint, pixel) {
  clampViewport(docPoint);
  if (!pixel) return;
  const { w: docW, h: docH } = state.docSize;
  const maxX = Math.max(0, docW - state.viewport.w);
  const maxY = Math.max(0, docH - state.viewport.h);
  applyDisplaySize();
  const rect = board.getBoundingClientRect();
  const perPixelX = state.viewport.w / Math.max(1, rect.width);
  const perPixelY = state.viewport.h / Math.max(1, rect.height);
  state.viewport.x = Math.max(0, Math.min(maxX, Math.round(docPoint.x - pixel.x * perPixelX)));
  state.viewport.y = Math.max(0, Math.min(maxY, Math.round(docPoint.y - pixel.y * perPixelY)));
}

function toCanvas(point) {
  return { x: point.x - state.viewport.x, y: point.y - state.viewport.y };
}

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

function backgroundToCss(background) {
  if (!background || typeof background !== "object") return "#ffffff";
  const channel = (value) => Math.max(0, Math.min(255, Math.round(Number(value) || 0)));
  return "rgb(" + channel(background.r) + "," + channel(background.g) + "," + channel(background.b) + ")";
}

function isTextInputTarget(target) {
  if (!target) return false;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) {
    return true;
  }
  return Boolean(target.isContentEditable);
}

const HUMAN_ERROR_LABELS = {
  permission_denied: "权限不足或令牌无效",
  unauthorized: "需要身份令牌",
  reference_not_found: "未找到目标文档或对象",
  conflict: "操作冲突（可能被只读模式或并发修改拦截）",
  invalid_argument: "参数无效",
  precondition_failed: "前置条件未满足",
  resource_exhausted: "系统资源不足或已达上限",
  network: "网络连接失败",
  not_json: "服务端返回了非 JSON 响应",
  bad_json: "服务端响应解析失败",
};

function formatHumanError(code, detail) {
  const label = HUMAN_ERROR_LABELS[code] || code || "未知错误";
  return detail ? label + "：" + detail : label;
}

function openInputModal(opts) {
  const { title, description = "", placeholder = "", defaultValue = "", password = false, submitText = "确定", cancelText = "取消" } = opts || {};
  return new Promise((resolve) => {
    const prevFocus = document.activeElement;
    const backdrop = document.createElement("div");
    backdrop.className = "yanshi-modal-backdrop";
    backdrop.setAttribute("role", "dialog");
    backdrop.setAttribute("aria-modal", "true");
    const box = document.createElement("div");
    box.className = "yanshi-modal";
    const h3 = document.createElement("h3");
    h3.textContent = title || "输入";
    box.appendChild(h3);
    if (description) {
      const desc = document.createElement("p");
      desc.textContent = description;
      box.appendChild(desc);
    }
    const input = document.createElement("input");
    input.type = password ? "password" : "text";
    input.placeholder = placeholder;
    input.value = defaultValue;
    box.appendChild(input);
    const actions = document.createElement("div");
    actions.className = "yanshi-modal-actions";
    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.textContent = cancelText;
    const okBtn = document.createElement("button");
    okBtn.type = "button";
    okBtn.textContent = submitText;
    actions.append(cancelBtn, okBtn);
    box.appendChild(actions);
    backdrop.appendChild(box);
    document.body.appendChild(backdrop);

    const cleanup = (val) => {
      document.removeEventListener("keydown", onKey, true);
      backdrop.remove();
      if (prevFocus && typeof prevFocus.focus === "function") prevFocus.focus();
      resolve(val);
    };
    const onKey = (ev) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        cleanup(null);
      } else if (ev.key === "Enter" && !ev.isComposing) {
        ev.preventDefault();
        ev.stopPropagation();
        cleanup(input.value);
      }
    };
    document.addEventListener("keydown", onKey, true);
    backdrop.addEventListener("pointerdown", (ev) => {
      if (ev.target === backdrop) cleanup(null);
    });
    cancelBtn.addEventListener("click", () => cleanup(null));
    okBtn.addEventListener("click", () => cleanup(input.value));
    input.focus();
    input.select();
  });
}

let __authPromptInFlight = null;
async function promptForAuthToken(status) {
  if (__authPromptInFlight) return __authPromptInFlight;
  __authPromptInFlight = openInputModal({
    title: status === 401 ? "需要访问令牌（401）" : "权限不足（403）",
    description: "请输入该文档的 Capability Token（64 位十六进制），或留空取消：",
    placeholder: "粘贴 Capability Token…",
    defaultValue: state.token || "",
    password: true,
    submitText: "应用并重试",
  }).then((val) => {
    __authPromptInFlight = null;
    if (val === null) return false;
    const trimmed = val.trim();
    if (!trimmed) return false;
    state.token = trimmed;
    try { sessionStorage.setItem("yanshi.token." + (state.docId || "default"), trimmed); } catch (_) {}
    return true;
  });
  return __authPromptInFlight;
}

let __busyCount = 0;
function setBusyIndicator(active, label) {
  let pill = document.getElementById("yanshiBusyPill");
  if (!pill) {
    pill = document.createElement("div");
    pill.id = "yanshiBusyPill";
    pill.className = "yanshi-busy-pill";
    pill.innerHTML = '<span class="yanshi-busy-spinner"></span><span class="yanshi-busy-text"></span>';
    document.body.appendChild(pill);
  }
  __busyCount = Math.max(0, __busyCount + (active ? 1 : -1));
  if (__busyCount > 0) {
    const txt = pill.querySelector(".yanshi-busy-text");
    if (txt && label) txt.textContent = label;
    pill.style.display = "flex";
  } else {
    pill.style.display = "none";
  }
}

async function withBusyIndicator(label, fn) {
  setBusyIndicator(true, label);
  try {
    return await fn();
  } finally {
    setBusyIndicator(false);
  }
}

function log(line, cls, forceNotice) {
  const el = document.createElement("div");
  el.textContent = line;
  if (cls) el.style.color = cls;
  $("log").prepend(el);
  while ($("log").childElementCount > 200) $("log").lastChild.remove();
  if (cls === "#c33" || cls === "#c93" || forceNotice === true) stageNotice(line);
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
    let value;
    try {
      const response = await local(req);
      const __ctype = String((response.headers && response.headers.get("content-type")) || "");
      if (__ctype && __ctype.indexOf("json") < 0) {
        const __rawBytes = new Uint8Array(await response.arrayBuffer());
        const __blob = new Blob([__rawBytes], { type: __ctype || "application/octet-stream" });
        const __url = URL.createObjectURL(__blob);
        value = { ok: true, raw: true, raw_bytes: __rawBytes, raw_url: __url, image_url: __url,
                  content_type: __ctype, bytes: __rawBytes.byteLength, source: "bytes" };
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
  $("last").textContent = JSON.stringify(value).slice(0, 600);
  if (value.ok) {
    if (value.head !== undefined) window.yanshiStats.serverHead = value.head;
    if (value.head !== undefined) setStatus({ head: value.head, dirty: (value.dirty_tiles || 0) });
    const trackable = name !== "revert" && name !== "reapply" ? responseAtomIdOf(value) : null;
    afterMutation(trackable, {
      skipRefresh: options.refresh === false,
      dirtyBox: value.dirty_bbox || null,
    });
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
  const __ctype = String((response.headers && response.headers.get("content-type")) || "");
  if (__ctype && __ctype.indexOf("json") < 0) {
    const __blob = await response.blob();
    const __url = URL.createObjectURL(__blob);
    return { ok: true, raw: true, raw_url: __url, image_url: __url,
             content_type: __ctype, bytes: __blob.size, source: "bytes" };
  }
  const value = await response.json();
  const __authDetail = String((value && value.context && value.context.detail) || value.reason || value.message || "");
  const __isTokenAuthError = response.status === 401 || (response.status === 403 && /token|令牌|认证|授权|unauth|Role/i.test(__authDetail));
  if (__isTokenAuthError && !options._authRetried && !window.__pwaLocalOnly) {
    const updated = await promptForAuthToken(response.status);
    if (updated) {
      return callToolServer(name, args, { ...options, _authRetried: true });
    }
  }
  if (mutating) outboxNoteNetwork(true);
  $("last").textContent = JSON.stringify(value).slice(0, 600);
  if (value.ok) {
    if (value.head !== undefined) window.yanshiStats.serverHead = value.head;
    if (value.head !== undefined) setStatus({ head: value.head, dirty: (value.dirty_tiles || 0) });
    const trackable = name !== "revert" && name !== "reapply" ? responseAtomIdOf(value) : null;
    afterMutation(trackable, {
      skipRefresh: options.refresh === false,
      dirtyBox: value.dirty_bbox || null,
    });
  } else {
    const __code = value.error_code || value.error || value.reason || "unknown";
    const __detail =
      (value.context && value.context.detail) || value.reason || value.message || "";
    log(formatHumanError(__code, __detail), "#c33");
  }
  return value;
}

let thumbTimer = null;
let thumbInFlight = false;
let thumbLagReads = 0;
let thumbLastHead; // 上一次读数时的 `head` ⇒ head 一变就是新的一轮 ✓ 计数归零 ✓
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
    if (value.head_seq !== undefined) {
      window.yanshiStats.serverHead = Number(value.head_seq);
      setStatus({ head: value.head_seq, rendered: value.rendered_seq });
    }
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
    const module = await import("/wasm/yanshi_wasm.js");
    const { ensureWasmInit } = await import("/api-local.js");
    await ensureWasmInit(module);
    state.wasm = module;
    window.yanshiStats.wasm = true;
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

function localKernelUnusableNow(why) {
  state.kernel = null;
  window.yanshiStats.kernelLoadFailures = (window.yanshiStats.kernelLoadFailures || 0) + 1;
  const firstTime = !localKernelUnusable;
  localKernelUnusable = true;
  log(uiTemplate("本地内核装载失败：{why} ⇒ 这一页改用服务端渲染", { why }), "#c33");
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
  window.yanshiStats.lastIncrementalAtoms = Array.isArray(atoms.atoms) ? atoms.atoms.length : -1;
  if (!atoms.ok) {
    log(uiTemplate("读取原子失败：{body}", { body: JSON.stringify(atoms).slice(0, 160) }), "#c33");
    return false;
  }
  const rebuilt = !state.kernel || since === 0;
  if (!state.kernel || since === 0) {
    try {
      const prevKernel = state.kernel;
      if (prevKernel && typeof prevKernel["free"] === "function") {
        try { prevKernel["free"](); } catch (_) {}
      }
      state.kernel = new state.wasm.WasmKernel(state.docId, 256, w, h, 64 * 1024 * 1024);
      if (new URLSearchParams(location.search).has("debug")) window.yanshiKernel = state.kernel;
      verifyKernelSurface(state.kernel);
      window.yanshiKernelReady = true;
      await repopulateKernelBlobs(state.kernel, atoms.atoms);
    } catch (error) {
      window.yanshiKernelReady = false;
      return localKernelUnusableNow("初始化或回填内核失败：" + String((error && error.message) || error).slice(0, 80));
    }
    let loaded;
    try {
      loaded = JSON.parse(state.kernel.load_atoms_json(JSON.stringify(atoms.atoms)));
    } catch (error) {
      return localKernelUnusableNow("装载时内核抛了：" + String((error && error.message) || error).slice(0, 80));
    }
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
  if (rebuilt) await replayOfflineBrushJournal();
  void refreshSelectionHint();
  return true;
}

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
  const asyncFn = state.kernel && state.kernel.render_region_rgba_async;
  if (typeof asyncFn === "function") {
    return Promise.resolve()
      .then(() => asyncFn.call(state.kernel, x0, y0, cw, ch))
      .then((view) => {
        paintRegionPixels(view, x0, y0, cw, ch, vx, vy, w, h, started);
      })
      .catch((error) => {
        reportPaintError("异步区域渲染", error);
      });
  }
  const rgbaView = state.kernel.render_region_rgba(x0, y0, cw, ch);
  const rgba = rgbaView ? Uint8Array.from(rgbaView) : rgbaView;
  return paintRegionPixels(rgba, x0, y0, cw, ch, vx, vy, w, h, started);
}

function paintRegionPixels(rgbaView, x0, y0, cw, ch, vx, vy, w, h, started) {
  const rgba = rgbaView ? Uint8Array.from(rgbaView) : rgbaView;
  if (!rgba || rgba.length < cw * ch * 4) {
    queueServerBlit([x0, y0, cw, ch]);
    return;
  }
  const renderedAt = performance.now();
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
    pushBlitLog({
      reason: "empty-clip " + JSON.stringify([x0, y0, w, h]), area: w * h,
      at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
    });
    return 0;
  }
  await settleFrames();
  pushBlitLog({
    reason: "fetch: call render_region", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  const value = await callTool(
    "render_region",
    { region: { x: x0, y: y0, w, h }, raw: true },
    { refresh: false },
  );
  pushBlitLog({
    reason: "fetch: got region url", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  const url = value.raw_url || value.thumb_url;
  if (!url) {
    pushBlitLog({
      reason: "no-url " + JSON.stringify([x0, y0, w, h]), area: w * h,
      at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
    });
    return 0;
  }
  pushBlitLog({
    reason: "fetch: downloading bytes", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  const bytes = (value.raw_bytes instanceof Uint8Array)
    ? new Uint8ClampedArray(value.raw_bytes.buffer, value.raw_bytes.byteOffset, value.raw_bytes.byteLength)
    : new Uint8ClampedArray(await fetchOrLocal(api(url)).then((r) => r.arrayBuffer()));
  pushBlitLog({
    reason: "fetch: bytes downloaded", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
  if (bytes.length < w * h * 4) {
    pushBlitLog({
      reason: "short-bytes " + bytes.length + "/" + (w * h * 4),
      area: w * h, at: Math.round(performance.now()),
      serverInk: -1, canvasInk: -1,
    });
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
      pushBlitLog({
        reason: "skipped-blank-over-ink " + JSON.stringify([x0, y0, w, h]),
        area: w * h,
        at: Math.round(performance.now()),
        serverInk,
        canvasInk,
      });
      return 0;
    }
    if (canvasInk > 0 && serverBlitForceBlank) {
      pushBlitLog({
        reason: "applied-authoritative-blank " + JSON.stringify([x0, y0, w, h]),
        area: w * h, at: Math.round(performance.now()),
        serverInk, canvasInk,
      });
    }
  }
  serverBlitForceBlank = false;
  {
    const patchSeq = Number(value.head_seq || 0);
    const knownSeq = Number(window.yanshiStats.serverHead || state.localSeq || 0);
    if (patchSeq > 0 && knownSeq > 0 && patchSeq < knownSeq) {
      window.yanshiStats.staleBlitsSkipped = (window.yanshiStats.staleBlitsSkipped || 0) + 1;
      pushBlitLog({
        reason: "skipped-stale " + patchSeq + "<" + knownSeq + " " + JSON.stringify([x0, y0, w, h]),
        area: w * h, at: Math.round(performance.now()), serverInk, canvasInk: -1,
      });
      return 0;
    }
  }
  ctx.putImageData(new ImageData(bytes, w, h), Math.round(x0 - vx), Math.round(y0 - vy));
  if (DEBUG) {
    const destX = Math.round(x0 - vx);
    const destY = Math.round(y0 - vy);
    const back = ctx.getImageData(destX, destY, w, h).data;
    let landed = 0;
    for (let i = 0; i < back.length; i += 4) {
      if (back[i + 3] > 32 && !(back[i] > 245 && back[i + 1] > 245 && back[i + 2] > 245)) landed += 1;
    }
    pushBlitLog({
      reason: "landed " + landed + "/" + serverInk, area: w * h,
      at: Math.round(performance.now()), serverInk, canvasInk: landed,
    });
  }
  window.yanshiStats.serverBlits = (window.yanshiStats.serverBlits || 0) + 1;
  window.yanshiStats.lastServerBlitArea = w * h;
  window.yanshiStats.lastArea = w * h;
  window.yanshiStats.lastServerBlitReason = "box " + JSON.stringify([x0, y0, w, h]);
  pushBlitLog({
    reason: window.yanshiStats.lastServerBlitReason,
    area: w * h,
    at: Math.round(performance.now()),
    serverInk,
  });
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

let serverBlitBusy = false;
let serverBlitChain = Promise.resolve();
let serverBlitPending = false;
let serverBlitBox = null;
let serverBlitWhole = false;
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
  if (!state.token) return Promise.resolve();
  if (options && options.allowBlank) serverBlitForceBlank = true;
  if (bbox) serverBlitBox = unionBox(serverBlitBox, bbox);
  else serverBlitWhole = true;
  if (serverBlitBusy) {
    serverBlitPending = true;
    const current = serverBlitChain;
    return current.then(() => serverBlitChain).catch(() => {});
  }
  const __blitStarted = performance.now();
  serverBlitBusy = true;
  serverBlitChain = blitServerViewport()
    .catch((error) => {
      pushBlitLog({
        reason: "threw " + String((error && error.message) || error),
        area: -1, at: Math.round(performance.now()), serverInk: -1, canvasInk: -1,
      });
      window.yanshiStats.blitErrors = (window.yanshiStats.blitErrors || 0) + 1;
    })
    .finally(() => {
    window.yanshiStats.lastApplyMs = performance.now() - __blitStarted;
    window.yanshiStats.lastServerMs = performance.now() - __blitStarted;
    serverBlitBusy = false;
    if (serverBlitPending) { serverBlitPending = false; queueServerBlit(); }
    else serverBlitForceBlank = false;
  });
  return serverBlitChain;
}

async function blitServerViewport() {
  if (!serverBlitWhole && serverBlitBox) {
    const box = serverBlitBox;
    serverBlitBox = null;
    return blitServerBox(box);
  }
  serverBlitBox = null;
  serverBlitWhole = false;
  window.yanshiStats.lastServerBlitReason = "viewport";
  pushBlitLog({
    reason: "viewport",
    area: 0,
    at: Math.round(performance.now()),
  });
  const { x, y, w, h } = state.viewport;
  return blitServerBox([x, y, w, h]);
}

function drawKernelBox(bbox) {
  if (!bbox) return;
  const x = Math.max(0, Math.floor(bbox[0]));
  const y = Math.max(0, Math.floor(bbox[1]));
  const w = Math.max(1, Math.ceil(bbox[2]));
  const h = Math.max(1, Math.ceil(bbox[3]));
  drawKernelRegion(x, y, w, h);
}

function drawKernelDirty(report) {
  drawKernelBox(report && report.dirty_bbox);
}

async function updatePreviewOverlay(pending) {
  const started = performance.now();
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
  await queueServerBlit(response.dirty_bbox);
  const elapsed = performance.now() - started;
  window.yanshiStats.lastOverlayMs = elapsed;
  window.yanshiStats.overlayApplies = (window.yanshiStats.overlayApplies || 0) + 1;
  if (typeof window.yanshiStats.firstStrokeMs !== "number") {
    window.yanshiStats.firstStrokeMs = elapsed;
    $("firstStroke").textContent = elapsed.toFixed(2) + "ms";
  }
}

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

async function resync() {
  window.yanshiStats.resyncs += 1;
  const __rsFrom = state.localSeq || 0;
  window.yanshiStats.lastResync = { at: Math.round(performance.now()), branch: "enter",
                                    from: __rsFrom, applied: -1, localSeq: __rsFrom };
  if (window.__refreshReferenceOverlay) void window.__refreshReferenceOverlay();
  if (!state.wasm) {
    needsServerPixels = true;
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

function afterMutation(atomId, options = {}) {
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
  window.yanshiStats.lastPaintAfterCommit = {
    needsServerPixels: !!needsServerPixels,
    blitBox: needsServerPixels ? (options.dirtyBox || null) : null,
    blankSkipped: window.yanshiStats.blankBlitsSkipped || 0,
    at: Math.round(performance.now()),
  };
  scheduleThumbRefresh();
  void refreshHistory();
}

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
  const { w, h } = state.docSize;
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
  const width = server.width || w;
  const height = server.height || h;
  const localView = await kernelRenderRgba(0, 0, width, height);
  const localPixels = localView ? Uint8Array.from(localView) : localView;
  if (localPixels.length === 0) {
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

function readNewSize() {
  const w = Math.floor(Number($("newWidth").value));
  const h = Math.floor(Number($("newHeight").value));
  if (!(w > 0) || !(h > 0)) return null;
  if (w > 8192 || h > 8192) return null;
  return { w, h };
}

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

window.yanshiCallTool = (tool, args, options) =>
  callTool(tool, args || {}, options || { refresh: false });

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

let pendingDelete = "";

function askDeleteDocument(docId) {
  pendingDelete = docId;
  const dialog = $("deleteDialog");
  if ($("deleteWhat")) $("deleteWhat").textContent = uiText("要删掉的是：" + docId);
  if ($("deleteError")) $("deleteError").textContent = "";
  if (typeof dialog.showModal === "function") dialog.showModal();
  else dialog.setAttribute("open", "");
}

async function confirmDeleteDocument() {
  const docId = pendingDelete;
  const error = $("deleteError");
  if (!docId) return;
  try {
    let deleteToken = "";
    const opened = await fetch("/api/documents?role=owner", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: docId }),
    }).then((r) => r.json()).catch(() => null);
    if (opened && opened.token) deleteToken = opened.token;
    else if (docId === state.docId && state.token) deleteToken = state.token;
    const url =
      "/api/documents/" + encodeURIComponent(docId) + "?confirm=" + encodeURIComponent(docId) +
      (deleteToken ? "&token=" + encodeURIComponent(deleteToken) : "");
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

function describeFailure(value) {
  if (!value) return "没有响应";
  const code = value.error_code || value.code || "unknown";
  const detail = (value.context && value.context.detail) || value.message || "";
  return code + (detail ? "：" + String(detail).slice(0, 200) : "");
}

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

function hexToUnit(hex) {
  const value = String(hex || "#000000").replace("#", "");
  const int = Number.parseInt(value.length === 3 ? value.replace(/(.)/g, "$1$1") : value, 16);
  return [((int >> 16) & 255) / 255, ((int >> 8) & 255) / 255, (int & 255) / 255];
}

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

function mediumTipSize(spec) {
  const requested = Number($("size").value);
  const wanted = Number.isFinite(requested) && requested > 0 ? requested : spec.maxDab;
  return Math.max(1, Math.min(wanted, spec.maxDab));
}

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

let mediumDabCounter = 0;
const nextDabSeed = () => ((mediumDabCounter++ * 0x9E3779B1) ^ 0x5BF03635) >>> 0;

let mediumBatchSession = null;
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

function pressureOf(point) {
  if (!point) return null;
  const value = point.pressure;
  if (value === undefined || value === null) return null;
  const number = Number(value);
  if (!Number.isFinite(number)) return null;
  return Math.max(0, Math.min(1, number));
}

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
    const baseInkLoad = inkLoadState.infinite ? 1 : Math.max(0.08, inkLoadState.bellyInk);
    const tipDecay = inkLoadState.tipDip ? (0.22 + 0.78 * Math.exp(-travelled / Math.max(24, size * 14))) : 1;
    const load = Math.max(0, (baseInkLoad - travelled / (size * 40)) * tipDecay);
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

async function promptDocument() {
  const input = await openInputModal({
    title: "打开或新建文档",
    description: "输入文档 id（不存在则新建）：",
    defaultValue: state.docId || "default",
    placeholder: "例如 default",
    submitText: "打开",
  });
  if (input === null) return;
  const docId = input.trim();
  if (!docId) return;
  await switchDocument(docId);
}

async function switchDocument(docId, token, size) {
  if (state.socket) {
    const previous = state.socket;
    state.socket = null; // 先置空，onclose 便不会重连
    try { previous.close(); } catch (_) { /* 已关闭 */ }
  }
  window.yanshiKernelReady = false;
  state.docId = docId;
  state.token = token || "";
  state.pendingSize = size || null;
  state.localSeq = 0;
  window.yanshiStats.serverHead = 0;
  window.yanshiStats.kernelHead = 0;
  state.undoStack = [];
  state.redoStack = [];
  updateUndoStatus();
  state.dragging = null;
  state.points = [];
  $("log").innerHTML = "";
  $("last").textContent = "";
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

let documentPanelsBound = false;

async function warmKernel() {
  (window.__appMarks = window.__appMarks || []).push("warm:enter");
  const started = performance.now();
  if (!documentPanelsBound) {
    setupAnnotationPanel();
    setupObjectPanel();
    setupCheckpointPanel();
    documentPanelsBound = true;
  }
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
    await refreshPreview();
  }
}

async function refreshAfterHistoryStep() {
  if (state.wasm) {
    await loadKernel(0);
  }
  needsServerPixels = true;
  await queueServerBlit(null, { allowBlank: true });
  await refreshPreview(true); // 缩略图走服务端路径（跳过内核乐观分支 ✓）
  scheduleThumbRefresh();
  void refreshHistory();
}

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

async function refreshUndoStatusFromServer() {
  if (!state.token) return;
  try {
    const value = await callTool("get_undo_status", {}, { refresh: false });
    if (!value || value.ok === false) return;
    const n = value.remaining_gestures;
    if (typeof n === "number") {
      state.remainingUndo = n;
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

let effectCatalog = { adjustment: [], filter: [] };

async function loadEffectCatalog() {
  const value = await fetchOrLocal(api("/api/effects"), {
    method: "GET",
    headers: { "content-type": "application/json" },
  }).then(jsonOrError);
  effectCatalog = { adjustment: value.adjustments || [], filter: value.filters || [] };
  fillEffectNames();
}

function fillEffectNames() {
  const kind = $("effectKind").value;
  const select = $("effectName");
  const previous = select.value;
  select.innerHTML = "";
  for (const name of effectCatalog[kind] || []) select.appendChild(new Option(name, name));
  if (previous && (effectCatalog[kind] || []).includes(previous)) select.value = previous;
}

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

function sayEffect(line, verdict) {
  const out = $("effectInfo");
  if (out) out.textContent = line;
  const note = $("effectNote");
  if (note) note.hidden = !(verdict && verdict.noOp);
}

function refusalVenue() {
  return serverRenderPreferred() ? "服务端" : "本地内核";
}

function failureCode(value) {
  return String((value && (value.error_code || value.error)) || "unknown");
}

async function effectFingerprint(region) {
  const value = await callTool("render_region", { region }, { refresh: false });
  if (value && value.ok && typeof value.blob_hash === "string") return { hash: value.blob_hash, code: null };
  return { hash: null, code: (value && value.error_code) || null };
}

async function effectReadback() {
  const value = await callTool("list_effects", {}, { refresh: false });
  const list = value && value.ok && Array.isArray(value.effects) ? value.effects : [];
  const byId = {};
  for (const effect of list) if (effect && effect.object_id) byId[effect.object_id] = effect;
  return { list, byId };
}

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

let editingEffectId = null;

function clearEffectEditing() {
  editingEffectId = null;
  const button = $("effectApply");
  if (button) button.textContent = uiText("应用");
}

async function refreshEffects() {
  const value = await callTool("list_effects", {}, { refresh: false });
  const list = $("effectsList");
  if (!value.ok) {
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

function renderEffectsRowHighlight() {
  void refreshEffects();
}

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

async function refreshChangesets() {
  const listed = await callTool("get_changesets", { limit: 20 }, { refresh: false }).catch(() => null);
  changesetCache = (listed && (listed.changesets)) || [];
  renderChangesetList();
}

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
      state.undoStack = headBefore ? [{ kind: "head", id: headBefore }] : [];
      state.redoStack = [];
      updateUndoStatus();
      log("已回到 #" + atom.seq + "（可点撤销回到跳转前）");
      await refreshAfterHistoryStep();
    });
    row.append(seq, kindLabel, actorLabel, detail, jump);
    list.appendChild(row);
  }
  if (atoms.length === 0) list.textContent = uiText("（没有匹配的原子）");
  fillHistoryFilters(atoms);
}

function currentHeadAtomId() {
  let best = null;
  for (const atom of historyAtoms) {
    if (!best || (atom.seq || 0) > (best.seq || 0)) best = atom;
  }
  return best ? atomIdOf(best) : null;
}

function atomIdOf(atom) {
  if (!atom) return null;
  const value = atom.atom_id || atom.id;
  return value ? String(value) : null;
}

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

let annotationCache = [];
let annotationShowResolved = false;
let annotationSelected = null;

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

function annotationTextOf(item) {
  return typeof item.content === "string" ? item.content : "";
}

function annotationResolved(item) {
  return item.status === "resolved" || item.status === "rejected";
}

function annotationScreenOf(point) {
  const rect = board.getBoundingClientRect();
  const scaleX = rect.width / Math.max(1, board.width);
  const scaleY = rect.height / Math.max(1, board.height);
  return {
    x: rect.left + (point.x - state.viewport.x) * scaleX,
    y: rect.top + (point.y - state.viewport.y) * scaleY,
  };
}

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

async function refreshCheckpoints() {
  const listed = await callTool("get_checkpoints", {}, { refresh: false }).catch(() => null);
  checkpointCache = (listed && (listed.checkpoints || listed.items)) || [];
  renderCheckpointList();
}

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

function setupCheckpointPanel() {
  const create = $("checkpointCreate");
  if (create) create.addEventListener("click", () => { void createCheckpoint(); });
  const reload = $("checkpointReload");
  if (reload) reload.addEventListener("click", () => { void refreshCheckpoints(); });
}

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

async function refreshObjects() {
  if (!state.layerId) { objectCache = []; renderObjectList(); return; }
  const listed = await callTool("list_objects", { layer_id: state.layerId }, { refresh: false }).catch(() => null);
  objectCache = (listed && (listed.objects || listed.items)) || [];
  renderObjectList();
}

function checkedObjects() {
  return objectCache.map((item) => item.object_id).filter((id) => objectChecked.has(id));
}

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

function onFilePicked(el, label, fn) {
  if (!el) return;
  el.addEventListener("change", () => {
    void fn().catch((error) => {
      log(label + "没走通：" + String((error && (error.name + ": " + error.message)) || error || "unknown"), "#c33");
    });
  });
}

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

async function refreshComments() {
  const list = $("commentList");
  if (!list) return;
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

async function refreshSuggestions() {
  const box = $("suggestionStatus");
  const args = {};
  if (box && box.value) args.status = box.value;
  const listed = await callTool("list_suggestions", args, { refresh: false }).catch(() => null);
  suggestionCache = (listed && (listed.suggestions || listed.items)) || [];
  renderSuggestionList();
}

function setupSuggestionPanel() {
  const reload = $("suggestionReload");
  if (reload) reload.addEventListener("click", () => { void refreshSuggestions(); });
  const box = $("suggestionStatus");
  if (box) box.addEventListener("change", () => { void refreshSuggestions(); });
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

async function storageReport() {
  const value = await callToolChecked("blob_gc", {}, "统计存储");
  if (value && value.ok) {
    renderStorageReport(value);
    log("存储统计 ✓：活跃 " + (value.active ? value.active.blobs : "?") + " 个｜孤儿 " +
        (value.orphan ? value.orphan.blobs : "?") + " 个（" + humanBytes(value.orphan ? value.orphan.bytes : 0) + "）" +
        "｜已过 TTL 可回收 " + (value.collectible ? value.collectible.blobs : "?") + " 个 ✓");
  }
}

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

function setupStoragePanel() {
  const report = $("storageReport");
  if (report) report.addEventListener("click", () => { void storageReport(); });
  const collect = $("storageCollect");
  if (collect) collect.addEventListener("click", () => { void storageMutate(false); });
  const demote = $("storageDemote");
  if (demote) demote.addEventListener("click", () => { void storageMutate(true); });
}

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

async function refreshAnnotations() {
  const listed = await callTool("list_annotations", {}, { refresh: false }).catch(() => null);
  const items = (listed && (listed.annotations || listed.items)) || [];
  annotationCache = items.map((item, index) => Object.assign({}, item, {
    number: item.number || index + 1,
  }));
  renderAnnotationList();
}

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

function note(text) {
  const info = $("anchorInfo");
  if (info) info.textContent = text;
}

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

async function callToolChecked(name, args, what) {
  const result = await callTool(name, args);
  if (result && result.offline) return result;
  if (!result || !result.ok) {
    const code = (result && result.error_code) || "unknown";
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
  color_burn: "颜色加深",
  difference: "差值",
  exclusion: "排除",
  hard_light: "强光",
  linear_light: "线性光",
  soft_light: "柔光",
  pin_light: "点光",
  hue: "色相",
  saturation: "饱和度",
  color: "颜色",
  luminosity: "明度",
};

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
function noteLayoutTab(key) {
  if (!LAYOUT_TABS.includes(key)) return;
  layoutState.tab = key;
  saveLayoutState();
}
function noteLayoutBrush(collapsed) {
  layoutState.brushCollapsed = !!collapsed;
  saveLayoutState();
}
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

function setupNumericGuards() {
  for (const el of document.querySelectorAll("input[type=number]")) {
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
  useServerRenderBox.checked = serverRenderPreferred();
  if (typeof window !== "undefined" && window.__pwaLocalOnly === true) {
    useServerRenderBox.checked = false;
    useServerRenderBox.disabled = true;
    const label = useServerRenderBox.closest("label") || useServerRenderBox.parentElement;
    if (label) {
      label.title = "本部署没有服务端 ⇒ 只能用本地内核；此开关不可用";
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
              const fullHash = hash.startsWith("sha256:") ? hash : ("sha256:" + hash);
              const response = await fetchOrLocal(blobUrl(fullHash));
              if (!response || !response.ok) return null;
              return new Uint8Array(await response.arrayBuffer());
            },
            onProgress: (done, total, phase) => {
              say(`${phase}　${done}/${total}`);
            },
          });
          const missNote = result.missingBlobs && result.missingBlobs.length
            ? `（⚠ 缺失 ${result.missingBlobs.length} 个位图）`
            : "";
          say(
            `✓ ${result.frames} 帧｜${(result.ms / 1000).toFixed(1)} 秒｜已下载 ${result.filename}${missNote}`,
            missNote ? "#c93" : "#2a7",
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

async function listLayers() {
  const value = await fetchOrLocal(api("/api/tools/list_layers"), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: "{}",
  }).then((r) => r.json()).catch(() => ({}));
  return value.layers || [];
}

async function refreshPreview(fromKernel = false) {
  const { w, h } = state.docSize;
  if (!fromKernel && kernelReady()) {
    state.docSize = { w, h };
    clampViewport();
    renderViewport();
    return;
  }
  const value = await callTool("render_region", {
    region: { x: 0, y: 0, w, h },
  }, { refresh: false });
  if (value.thumb_url) {
    preview.style.visibility = "visible";
    preview.onload = () => {
      if (window.yanshiStats.firstPaintMs === null && window.yanshiStats.bootAt) {
        window.yanshiStats.firstPaintMs = performance.now() - window.yanshiStats.bootAt;
        const firstPaint = $("firstPaint");
        if (firstPaint) firstPaint.textContent = window.yanshiStats.firstPaintMs.toFixed(0) + "ms";
      }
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
      if (event.kind === "revert" || event.kind === "reapply") {
        needsServerPixels = true;
        void queueServerBlit(null, { allowBlank: true });
      }
      scheduleThumbRefresh();
      if (navigator.onLine !== false && !liveLastRegion) {
      }
      if (!kernelReady() && Number(event.seq || 0) > Number(window.yanshiStats.serverHead || 0)) {
        window.yanshiStats.serverHead = Number(event.seq);
        if (event.kind !== "revert" && event.kind !== "reapply") {
          needsServerPixels = true;
          void queueServerBlit(null);
        }
      }
      if (kernelReady() && event.atom) {
        const response = JSON.parse(state.kernel.apply_atom_json(JSON.stringify(event.atom)));
        if (response.ok) {
          drawKernelDirty(response.report);
          state.localSeq = response.report.head;
          window.yanshiStats.kernelHead = response.report.head;
          window.yanshiStats.serverHead = event.seq;
          if (event.heavy && event.kind !== "declare_head") {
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
      const count = (message.event.keys || []).length;
      setStatus({ dirty: count });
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

function colorToCss() {
  const hex = ($("colorTo") || {}).value || "#000000";
  return { r: parseInt(hex.slice(1, 3), 16), g: parseInt(hex.slice(3, 5), 16), b: parseInt(hex.slice(5, 7), 16), a: 255 };
}

function duoToneEnabled() {
  return !!($("duoTone") || {}).checked;
}

function colorCss() {
  const hex = $("color").value;
  return { r: parseInt(hex.slice(1, 3), 16), g: parseInt(hex.slice(3, 5), 16), b: parseInt(hex.slice(5, 7), 16), a: 255 };
}

function smoothEnabled() {
  return !!($("smooth") || {}).checked;
}

function redraw() {
  syncOverlayGeometry();
  octx.clearRect(0, 0, overlay.width, overlay.height);
  pushBlitLog({
    reason: "clear octx.clearRect", area: -1, at: Math.round(performance.now()),
    serverInk: -1, canvasInk: -1,
  });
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

// 非对称伪压感状态机（仅无压感鼠标/触屏启用，真实数位笔严格透传，参数与 yanshi-ink-physics::input_dynamics 对齐）
let pseudoPressureSm = null;

function createPseudoPressureState(xPx, yPx, tSec, mode) {
  const initP = mode === "touch" ? 0.26 : 0.34;
  return {
    mode,
    lastX: xPx,
    lastY: yPx,
    lastT: tSec,
    startT: tSec,
    smoothP: initP,
    pressure: initP,
    smoothSpeed: 0,
    prevSpeed: 0,
    prevUx: 0,
    prevUy: 0,
    hasDir: false,
    turnBoost: 0,
    strokeLen: 0,
  };
}

function stepPseudoPressureState(sm, xPx, yPx, tSec) {
  const isMouse = sm.mode !== "touch";
  const rawDt = Math.max(0, tSec - sm.lastT);
  if (rawDt < 0.005) return sm.pressure;

  const dx = xPx - sm.lastX;
  const dy = yPx - sm.lastY;
  const dist = Math.hypot(dx, dy);
  sm.strokeLen += dist;

  const instSpeed = dist / Math.max(0.008, rawDt);
  const speedTau = instSpeed > sm.smoothSpeed ? 0.048 : 0.082;
  const speedAlpha = 1 - Math.exp(-rawDt / speedTau);
  sm.prevSpeed = sm.smoothSpeed;
  sm.smoothSpeed += (instSpeed - sm.smoothSpeed) * speedAlpha;

  const fastFlick = instSpeed > 480 && instSpeed > sm.smoothSpeed * 1.15;
  sm.turnBoost *= Math.exp(-rawDt / (fastFlick ? 0.022 : 0.12));
  if (dist >= 2.2) {
    const ux = dx / dist;
    const uy = dy / dist;
    if (sm.hasDir) {
      const dot = Math.max(-1, Math.min(1, ux * sm.prevUx + uy * sm.prevUy));
      if (dot < 0.82) {
        const turnMag = Math.max(0, Math.min(1, (0.82 - dot) / 1.02));
        const turnSpeedGate = Math.max(0, Math.min(1, (560 - instSpeed) / 300));
        const boost = Math.pow(turnMag, 1.5) * 0.10 * turnSpeedGate;
        if (boost > sm.turnBoost) sm.turnBoost = boost;
      }
    }
    sm.prevUx = ux;
    sm.prevUy = uy;
    sm.hasDir = true;
  }

  const speedFloor = isMouse ? 75 : 95;
  const speedCeil = isMouse ? 1200 : 1250;
  const pHigh = isMouse ? 0.78 : 0.74;
  const pLow = isMouse ? 0.16 : 0.18;
  const effSpeed = fastFlick
    ? sm.smoothSpeed + (instSpeed - sm.smoothSpeed) * 0.88
    : (instSpeed > sm.smoothSpeed ? sm.smoothSpeed + (instSpeed - sm.smoothSpeed) * 0.50 : sm.smoothSpeed);
  const sLin = Math.max(0, Math.min(1, (effSpeed - speedFloor) / (speedCeil - speedFloor)));
  const sCurve = sLin * sLin * (3 - 2 * sLin);
  const sPow = Math.pow(sCurve, isMouse ? 0.86 : 0.94);
  let targetP = pHigh + (pLow - pHigh) * sPow;

  const accel = (sm.smoothSpeed - sm.prevSpeed) / Math.max(0.012, rawDt);
  const accelBias = Math.max(-0.12, Math.min(0.08, -accel / 9500));
  targetP = Math.max(pLow, Math.min(pHigh, targetP + accelBias + sm.turnBoost));

  const heldS = Math.max(0, tSec - sm.startT);
  const effDwellSpeed = Math.max(sm.smoothSpeed, instSpeed * 0.85);
  const dwT = Math.max(0, Math.min(1, (220 - effDwellSpeed) / 155));
  const dwellGate = dwT * dwT * (3 - 2 * dwT);
  if (dwellGate > 0 && heldS > 0.045) {
    const dwellBoost = Math.max(0, Math.min(1, (heldS - 0.045) / 0.28));
    const dwellTarget = 0.50 + (pHigh * 0.82 - 0.50) * dwellBoost;
    targetP += (Math.max(targetP, dwellTarget) - targetP) * dwellGate;
  }

  const entryP = isMouse ? 0.34 : 0.28;
  if (heldS < 0.11 || sm.strokeLen < 12) {
    const timeEase = Math.max(0, Math.min(1, heldS / 0.11));
    const lenEase = Math.max(0, Math.min(1, sm.strokeLen / 12));
    const entryEase = Math.max(timeEase * timeEase, lenEase * 0.85);
    const eSmooth = entryEase * entryEase * (3 - 2 * entryEase);
    targetP = entryP + (targetP - entryP) * eSmooth;
  }

  const isReleasing = targetP < sm.smoothP;
  const flickReleaseT = isReleasing ? Math.max(0, Math.min(1, (instSpeed - 480) / 520)) : 0;
  const pTau = isReleasing
    ? (isMouse ? 0.028 : 0.042) + (0.013 - (isMouse ? 0.028 : 0.042)) * flickReleaseT
    : (isMouse ? 0.072 : 0.076);
  const alpha = 1 - Math.exp(-rawDt / pTau);
  sm.smoothP += (targetP - sm.smoothP) * alpha;

  const outTau = isReleasing ? 0.020 + (0.010 - 0.020) * flickReleaseT : 0.030;
  const alpha2 = 1 - Math.exp(-rawDt / outTau);
  let out = sm.pressure + (sm.smoothP - sm.pressure) * alpha2;
  const dtSafe = Math.max(0.008, rawDt);
  const maxUp = 2.0 * dtSafe;
  const maxDown = (3.2 + (7.8 - 3.2) * flickReleaseT) * dtSafe;
  out = sm.pressure + Math.max(-maxDown, Math.min(maxUp, out - sm.pressure));
  sm.pressure = Math.max(pLow, Math.min(pHigh, out));

  sm.lastX = xPx;
  sm.lastY = yPx;
  sm.lastT = tSec;
  return sm.pressure;
}

// 蓄墨与舔笔刮墨状态机（默认 infinite=true 保持向后兼容，阈值与 Rust InkLoadStateMachine 一致）
const inkLoadState = {
  bellyInk: 1.0,
  infinite: true,
  tipDip: false,
};

// 自然握笔倾角归零校准状态（仅对 pointerType === "pen" 的 tiltX/tiltY 生效）
const tiltZeroState = {
  zeroX: 0,
  zeroY: 0,
  deadzoneDeg: 6.0,
  calibrated: false,
  armed: false,
  lastRawX: null,
  lastRawY: null,
};

function applyCalibratedTilt(rawX, rawY) {
  tiltZeroState.lastRawX = rawX;
  tiltZeroState.lastRawY = rawY;
  if (tiltZeroState.armed) {
    tiltZeroState.zeroX = rawX;
    tiltZeroState.zeroY = rawY;
    tiltZeroState.calibrated = true;
    tiltZeroState.armed = false;
    syncInkLoadUi();
    log("握姿倾角已自动归零（基准 " + Math.round(rawX) + "°, " + Math.round(rawY) + "°）");
  }
  if (!tiltZeroState.calibrated) return { tiltX: rawX, tiltY: rawY };
  const dx = rawX - tiltZeroState.zeroX;
  const dy = rawY - tiltZeroState.zeroY;
  const mag = Math.hypot(dx, dy);
  if (mag <= tiltZeroState.deadzoneDeg) return { tiltX: 0, tiltY: 0 };
  const scale = (mag - tiltZeroState.deadzoneDeg) / mag;
  return {
    tiltX: Math.max(-90, Math.min(90, dx * scale)),
    tiltY: Math.max(-90, Math.min(90, dy * scale)),
  };
}

function calibrateTiltZero() {
  if (Number.isFinite(tiltZeroState.lastRawX) && Number.isFinite(tiltZeroState.lastRawY)) {
    tiltZeroState.zeroX = tiltZeroState.lastRawX;
    tiltZeroState.zeroY = tiltZeroState.lastRawY;
    tiltZeroState.calibrated = true;
    tiltZeroState.armed = false;
    syncInkLoadUi();
    log("握姿倾角已归零（当前基准 " + Math.round(tiltZeroState.zeroX) + "°, " + Math.round(tiltZeroState.zeroY) + "° ⇒ 视为直立中锋）");
    return { calibrated: true, zeroX: tiltZeroState.zeroX, zeroY: tiltZeroState.zeroY };
  }
  tiltZeroState.armed = true;
  syncInkLoadUi();
  log("校准待命：请用数位笔以自然握姿轻触画布一次，将自动记录中锋基准倾角");
  return { calibrated: false, armed: true };
}

function resetTiltZero() {
  tiltZeroState.zeroX = 0;
  tiltZeroState.zeroY = 0;
  tiltZeroState.calibrated = false;
  tiltZeroState.armed = false;
  syncInkLoadUi();
  log("已重置数位笔倾角校准");
  return { calibrated: false, zeroX: 0, zeroY: 0 };
}

function tipDipPaleCss(baseCss) {
  if (!baseCss || typeof baseCss !== "string") return "#d6d0c4";
  const m = baseCss.match(/^#([0-9a-f]{6})$/i);
  if (!m) return "#d6d0c4";
  const v = parseInt(m[1], 16);
  const r = (v >> 16) & 255;
  const g = (v >> 8) & 255;
  const b = v & 255;
  // 与宣纸底色 (#f3efe4) 混合 74% 生成笔腹淡墨尾色
  const mix = (c, paper) => Math.round(c * 0.26 + paper * 0.74).toString(16).padStart(2, "0");
  return "#" + mix(r, 243) + mix(g, 239) + mix(b, 228);
}

function toggleTipDip() {
  inkLoadState.tipDip = !inkLoadState.tipDip;
  syncInkLoadUi();
  log(inkLoadState.tipDip
    ? "已开启「笔尖蘸浓」：单笔内自动由笔尖浓墨过渡到笔腹淡墨"
    : "已关闭「笔尖蘸浓」：恢复均匀墨色");
  return { tipDip: inkLoadState.tipDip };
}

function inkLoadPhase(s = inkLoadState) {
  if (s.infinite) return "Infinite";
  const v = Math.max(0, Math.min(1, s.bellyInk));
  if (v <= 0.03) return "Empty";
  if (v <= 0.20) return "Low";
  if (v < 0.35) return "Dry";
  return "Wet";
}

function inkLoadDryBrushFactor(s = inkLoadState) {
  if (s.infinite) return undefined;
  const v = Math.max(0, Math.min(1, s.bellyInk));
  if (v >= 0.55) return 0;
  return Number(Math.max(0, Math.min(0.88, ((0.55 - v) / 0.43) * 0.85)).toFixed(3));
}

function syncInkLoadUi() {
  const readout = $("inkLoadReadout");
  const modeBtn = $("inkModeBtn");
  const phase = inkLoadPhase();
  if (readout) {
    if (inkLoadState.infinite) {
      readout.textContent = "∞";
    } else {
      const pct = Math.round(Math.max(0, Math.min(1, inkLoadState.bellyInk)) * 100);
      const tag = phase === "Wet" ? "润" : (phase === "Dry" ? "干" : (phase === "Low" ? "枯" : "尽"));
      readout.textContent = tag + " " + pct + "%";
    }
  }
  if (modeBtn) {
    modeBtn.setAttribute("aria-pressed", inkLoadState.infinite ? "false" : "true");
    modeBtn.textContent = inkLoadState.infinite ? "无限墨" : "有限墨";
  }
  const tipDipBtn = $("inkTipDipBtn");
  if (tipDipBtn) {
    tipDipBtn.setAttribute("aria-pressed", inkLoadState.tipDip ? "true" : "false");
  }
  const tiltBtn = $("tiltCalibrateBtn");
  if (tiltBtn) {
    tiltBtn.setAttribute("aria-pressed", tiltZeroState.calibrated ? "true" : "false");
    if (tiltZeroState.armed) {
      tiltBtn.textContent = "待落笔校准…";
    } else if (tiltZeroState.calibrated) {
      tiltBtn.textContent = "已校准";
    } else {
      tiltBtn.textContent = "校准握姿";
    }
  }
}

function wipeInk(minFloor = 0.12) {
  if (inkLoadState.infinite) {
    inkLoadState.infinite = false;
  }
  const prev = Math.max(0, Math.min(1, inkLoadState.bellyInk));
  const floor = Math.max(0.02, Math.min(0.50, Number.isFinite(minFloor) ? minFloor : 0.12));
  if (prev > floor + 0.005) {
    const drop = prev > 0.35 ? 0.22 : 0.10;
    inkLoadState.bellyInk = Math.max(floor, prev - drop);
  }
  syncInkLoadUi();
  const phase = inkLoadPhase();
  log("舔笔刮墨 ⇒ 墨量 " + Math.round(inkLoadState.bellyInk * 100) + "%（" + phase + "，保底 " + Math.round(floor * 100) + "% 不锁死）");
  return { bellyInk: inkLoadState.bellyInk, phase, infinite: inkLoadState.infinite };
}

function dipInk() {
  inkLoadState.bellyInk = 1.0;
  syncInkLoadUi();
  log("重新蘸墨 ⇒ 墨量 100%（" + inkLoadPhase() + "）");
  return { bellyInk: inkLoadState.bellyInk, phase: inkLoadPhase(), infinite: inkLoadState.infinite };
}

function drainInkAfterStroke(points, sizePx) {
  if (inkLoadState.infinite || !points || points.length < 2) return;
  let arc = 0;
  for (let i = 1; i < points.length; i += 1) {
    const a = points[i - 1];
    const b = points[i];
    const ax = Array.isArray(a) ? a[0] : a.x;
    const ay = Array.isArray(a) ? a[1] : a.y;
    const bx = Array.isArray(b) ? b[0] : b.x;
    const by = Array.isArray(b) ? b[1] : b.y;
    arc += Math.hypot(bx - ax, by - ay);
  }
  const denom = Math.max(120, (Number(sizePx) || 12) * 42);
  const consumed = Math.min(0.32, (arc / denom) * 0.14);
  inkLoadState.bellyInk = Math.max(0, inkLoadState.bellyInk - consumed);
  syncInkLoadUi();
}

function setupInkLoadControls() {
  const wipeBtn = $("inkWipeBtn");
  const dipBtn = $("inkDipBtn");
  const modeBtn = $("inkModeBtn");
  if (wipeBtn) wipeBtn.addEventListener("click", () => { wipeInk(0.12); });
  if (dipBtn) dipBtn.addEventListener("click", () => { dipInk(); });
  if (modeBtn) {
    modeBtn.addEventListener("click", () => {
      inkLoadState.infinite = !inkLoadState.infinite;
      if (inkLoadState.infinite) inkLoadState.bellyInk = 1.0;
      syncInkLoadUi();
      log(inkLoadState.infinite ? "墨量模式：无限墨（默认）" : "墨量模式：有限蓄墨（当前 " + Math.round(inkLoadState.bellyInk * 100) + "%）");
    });
  }
  const tipDipBtn = $("inkTipDipBtn");
  const tiltBtn = $("tiltCalibrateBtn");
  if (tipDipBtn) tipDipBtn.addEventListener("click", () => { toggleTipDip(); });
  if (tiltBtn) {
    tiltBtn.addEventListener("click", () => { calibrateTiltZero(); });
    tiltBtn.addEventListener("dblclick", () => { resetTiltZero(); });
  }
  syncInkLoadUi();
}

function localPoint(event) {
  if (event.type === "pointerdown" || !localPointRect) {
    localPointRect = board.getBoundingClientRect();
  }
  if (event.type === "pointerup") {
    state.lastPointerUpViewport = { x: state.viewport.x, y: state.viewport.y };
  }
  const rect = localPointRect;
  const hasRealPressure =
    typeof event.pressure === "number" &&
    (event.pointerType === "pen" ||
      (event.pointerType === "touch" && event.pressure > 0 && event.pressure !== 0.5));
  let pressure = hasRealPressure ? Math.max(0, Math.min(1, event.pressure)) : null;
  if (!hasRealPressure) {
    const tSec = ((typeof event.timeStamp === "number" && event.timeStamp > 0)
      ? event.timeStamp
      : performance.now()) / 1000;
    const pseudoMode = event.pointerType === "touch" ? "touch" : "mouse";
    if (event.type === "pointerdown") {
      pseudoPressureSm = createPseudoPressureState(event.clientX, event.clientY, tSec, pseudoMode);
      pressure = pseudoPressureSm.pressure;
    } else if (pseudoPressureSm && (event.type === "pointermove" || event.type === "pointerup")) {
      pressure = stepPseudoPressureState(pseudoPressureSm, event.clientX, event.clientY, tSec);
      if (event.type === "pointerup") pseudoPressureSm = null;
    }
  } else if (event.type === "pointerdown" || event.type === "pointerup") {
    pseudoPressureSm = null;
  }
  const docW = Number(state.docSize && state.docSize.w) > 0 ? Number(state.docSize.w) : board.width;
  const docH = Number(state.docSize && state.docSize.h) > 0 ? Number(state.docSize.h) : board.height;
  const pt = {
    x: state.viewport.x + (event.clientX - rect.left) * docW / rect.width,
    y: state.viewport.y + (event.clientY - rect.top) * docH / rect.height,
    pressure: pressure,
  };
  if (event.pointerType === "pen" && typeof event.tiltX === "number" && typeof event.tiltY === "number") {
    const calTilt = applyCalibratedTilt(event.tiltX, event.tiltY);
    pt.tiltX = calTilt.tiltX;
    pt.tiltY = calTilt.tiltY;
  }
  return pt;
}

let pendingStroke = null;
let panState = null;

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
  const side = 3;
  const x0 = Math.max(0, Math.min(state.docSize.w - side, x - 1));
  const y0 = Math.max(0, Math.min(state.docSize.h - side, y - 1));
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

const MOVE_TOOL = "move_object";
let localPointRect = null;
const MOVE_LAYER_TOOL = "move_layer";
let layerMoveState = null;
let mediumStrokeState = null;
let moveState = null;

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
  const preferred = candidates.filter((object) => object.layer_id === state.layerId);
  const pool = preferred.length > 0 ? preferred : candidates;
  pool.sort((a, b) => (a.z_index || 0) - (b.z_index || 0));
  return pool[pool.length - 1];
}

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

async function commitText(point) {
  const text = await openInputModal({
    title: "输入画布文本",
    description: "支持内置 ASCII 点阵与内嵌中日韩图集；也可以在上方选择系统字体。",
    placeholder: "请输入文本内容…",
    defaultValue: "",
    submitText: "落字",
  });
  if (text === null || text === "") return;
  const size = Number($("textSize").value) || 21;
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

const MASK_TOOLS = new Set(["mask_rect", "mask_ellipse"]);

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
  await refreshLayers();
  await resync();
}

const MASK_BRUSH_TOOLS = new Set(["mask_paint", "mask_erase"]);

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
  await refreshLayers();
  await resync();
}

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

function renderRangeMaskCurrent() {
  const out = $("rangeMaskCurrent");
  if (!out) return;
  const target = ($("rangeMaskTarget") || {}).value;
  const record = rangeMaskRecords.find((layer) => layer.layer_id === target);
  out.textContent = record && record.mask_id ? uiTemplate("该层当前蒙版 {id}", { id: record.mask_id }) : "该层当前没有蒙版";
}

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

function renderDodgeBurnCurrent() {
  const out = $("dodgeBurnCurrent");
  if (!out) return;
  const source = ($("dodgeBurnSource") || {}).value;
  const record = dodgeBurnRecords.find((layer) => layer.layer_id === source);
  if (!record) { out.textContent = uiText("请选择源图层"); return; }
  const prefix = (($("dodgeBurnName") || {}).value || "").trim() || record.name;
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

function fillRegionColor() {
  const hex = String((($("fillRegionColor") || {}).value || "#000000").replace("#", ""));
  const int = Number.parseInt(hex.length === 3 ? hex.replace(/(.)/g, "$1$1") : hex, 16) || 0;
  return { r: (int >> 16) & 255, g: (int >> 8) & 255, b: int & 255 };
}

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

const RETOUCH_TOOLS = new Set([
  "clone_stamp", "heal_stamp", "smudge",
  "liquify_push", "liquify_twirl", "liquify_pinch",
]);

const LOCK_BLOCKED_TOOLS = new Set([
  "brush", "rect", "ellipse", "erase",
  "clone_stamp", "heal_stamp", "smudge",
  "liquify_push", "liquify_twirl", "liquify_pinch",
  "medium_dab", "text", "move_layer",
]);

let stageNoticeTimer = null;
let stageNoticeSticky = false;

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

function refuseLockedLayer(layerId, what) {
  const record = layerLockById.get(layerId);
  if (!record || !record.locked) return false;
  stageNotice("「" + record.name + "」是锁定图层 ⇒ 服务端会拒绝（先解锁），这次没有发送请求。");
  log((what || "这一步") + "没有发送：「" + record.name + "」是锁定图层（服务端会回 permission_denied）⇒ 在「图层」面板点 🔓 解锁后再试", "#c33");
  return true;
}

board.addEventListener("pointerdown", (event) => {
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

board.addEventListener("wheel", (event) => {
  if (!state.docSize) return;
  event.preventDefault();
  const factor = event.deltaY < 0 ? 1.1 : (1 / 1.1);
  state.zoom = Math.max(0.1, Math.min(16, (state.zoom || 1) * factor));
  clampViewport();
  renderViewport();
}, { passive: false });

function wantsPanEvent(event) {
  return event.button === 1 || state.tool === "pan" || spaceHeld;
}

board.addEventListener("pointerdown", (event) => {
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
  const { w: docW, h: docH } = state.docSize;
  const viewW = state.viewport.w;
  const viewH = state.viewport.h;
  const x = Math.max(0, Math.min(Math.max(0, docW - viewW), Math.round(center.x - viewW / 2)));
  const y = Math.max(0, Math.min(Math.max(0, docH - viewH), Math.round(center.y - viewH / 2)));
  state.viewport = { x, y, w: viewW, h: viewH };
  renderViewport();
});
board.addEventListener("pointerup", (event) => {
  if (panState && (event.pointerId === undefined || panState.pointerId === event.pointerId ||
                   event.button === 1)) {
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
  }
});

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
  if (isTextInputTarget(event.target)) return;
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

window.addEventListener("keydown", (event) => {
  if (!kernelReady() || isTextInputTarget(event.target)) return;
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
  if (isTextInputTarget(target)) return;
  event.preventDefault();
  stageNotice("不用手动保存：每一笔都已经落盘了（顶栏「已保存」是同一份记录）", false);
});

board.addEventListener("pointerdown", (event) => {
  if (wantsPanEvent(event)) return;
  if (LOCK_BLOCKED_TOOLS.has(state.tool) &&
      refuseLockedLayer(state.layerId, "画布上的一笔")) {
    event.preventDefault();
    return;
  }
  if (state.tool === "text") {
    event.preventDefault();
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
  if (state.tool === "anchor") {
    const point = localPoint(event);
    fillAnchorFromPoint(point.x, point.y);
    event.preventDefault();
    return;
  }
  try { board.setPointerCapture(event.pointerId); } catch (_) { /* 合成事件无 pointerId */ }
  state.dragging = event.pointerId;
  state.points = [localPoint(event)];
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

let liveStroke = null;
let liveBlitBox = null;

let localBrushApi = null;
let localBrushLoading = null;
let liveLastRegion = null;
const localBrushText = new Map();

const brushAssetUrl = (name) => "/brushes/" + encodeURIComponent(name) + ".myb";

const brushAssetSafeName = (name) => name.replace(/%/g, "_pct_").replace(/#/g, "_n_");
const brushAssetUrlSafe = (name) =>
  "/brushes/" + encodeURIComponent(brushAssetSafeName(name)) + ".myb";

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
  const coalesced =
    typeof event.getCoalescedEvents === "function" ? event.getCoalescedEvents() : null;
  const samples = coalesced && coalesced.length > 0 ? coalesced : [event];
  const point = localPoint(samples[samples.length - 1]);
  if (state.tool === MOVE_LAYER_TOOL) {
    state.points = layerMoveState ? [layerMoveState.start, point] : [point];
    redraw();
    return;
  }
  if (state.tool === "medium_dab" && mediumStrokeState) {
    const spacing = Math.max(1, (Number($("size").value) || 6) / 8);
    let added = false;
    for (const ev of samples) {
      const sp = localPoint(ev);
      const last = mediumStrokeState.points[mediumStrokeState.points.length - 1];
      if (Math.hypot(sp.x - last.x, sp.y - last.y) >= spacing) {
        mediumStrokeState.points.push(sp);
        added = true;
      }
    }
    if (added) {
      state.points = mediumStrokeState.points.slice();
      redraw();
    }
    return;
  }
  if (state.tool === MOVE_TOOL) {
    state.points = moveState ? [moveState.start, point] : [point];
    if (moveState && state.selectedObject) {
      const dx = point.x - moveState.start.x;
      const dy = point.y - moveState.start.y;
      const [x, y, w, h] = moveState.bbox;
      const topLeft = toCanvas({ x: x + dx, y: y + dy });
      octx.clearRect(0, 0, overlay.width, overlay.height);
      pushBlitLog({
        reason: "clear octx.clearRect", area: -1, at: Math.round(performance.now()),
        serverInk: -1, canvasInk: -1,
      });
      octx.save();
      octx.strokeStyle = "#4a7dff";
      octx.lineWidth = 1;
      octx.setLineDash([4, 3]);
      octx.strokeRect(topLeft.x, topLeft.y, w, h);
      octx.restore();
    }
    return;
  }
  const TWO_CORNER_TOOLS = new Set(["rect", "ellipse", "select_rect", "mask_rect", "mask_ellipse",
                                    "mask_linear_gradient", "mask_radial_gradient"]);
  if (TWO_CORNER_TOOLS.has(state.tool)) {
    state.points = [state.points[0], point];
  } else {
    for (const ev of samples) state.points.push(localPoint(ev));
  }
  if (liveStroke) octx.clearRect(0, 0, overlay.width, overlay.height);
  if (!liveStroke && pendingStroke && state.points.length >= 2 &&
      !RETOUCH_TOOLS.has(state.tool) && !MASK_BRUSH_TOOLS.has(state.tool) &&
      !String(state.tool || "").startsWith("select_") &&
      !String(state.tool || "").startsWith("mask_")) {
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
  if (state.tool === "smart_select") {
    const pt = localPoint(event);
    state.points = [];
    try {
      await callTool("smart_select", {
        seed: [Math.round(pt.x), Math.round(pt.y)],
        tolerance: 24,
        mode: "new",
      });
      await refreshSelectionHint();
    } catch (error) {
      log("智能选区失败：" + (error && error.message ? error.message : String(error)), "#c33");
    }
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
    const atom = strokeAtom(pendingStroke, true);
    let settleBox = null;   // 提交之后要盖成权威像素的那块脏区（见下面注释）
    const headBefore = (() => {
      try { return JSON.parse(state.kernel.stats_json()).head_seq; } catch (e) { return null; }
    })();
    const committed = JSON.parse(state.kernel.commit_preview(JSON.stringify(atom)));
    const __kc = {
      at: Math.round(performance.now()), ok: !!committed.ok, seq: committed.seq ?? null,
      headBefore, hasBox: !!(committed.report && committed.report.dirty_bbox),
      box: (committed.report && committed.report.dirty_bbox) || null,
    };
    window.yanshiStats.lastKernelCommit = __kc;
    const __kcl = (window.yanshiStats.kernelCommitLog = window.yanshiStats.kernelCommitLog || []);
    __kcl.push(__kc);
    if (__kcl.length > 4) __kcl.shift();
    if (committed.ok) {
      state.localSeq = committed.seq;
      window.yanshiStats.kernelHead = committed.seq;
      if (committed.report && committed.report.dirty_bbox) {
        drawKernelDirty(committed.report);
        window.yanshiStats.commits = (window.yanshiStats.commits || 0) + 1;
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
      await resync();
    }
    pendingStroke = null;
  } else {
    if (state.points.length === 1 && (state.tool === "brush" || state.tool === "erase")) {
      const only = state.points[0];
      state.points.push({ x: only.x, y: only.y, pressure: only.pressure });
    }
    await commitShape();
  }
  state.points = [];
  redraw();
});

function strokeAtom(pending, final) {
  const color = colorCss();
  const size = Number($("size").value);
  const points = state.points.map((p) => {
    if (typeof p.tiltX === "number" || typeof p.tiltY === "number") {
      return {
        x: Math.round(p.x),
        y: Math.round(p.y),
        pressure: typeof p.pressure === "number" ? p.pressure : 1,
        tilt_x: typeof p.tiltX === "number" ? p.tiltX : 0,
        tilt_y: typeof p.tiltY === "number" ? p.tiltY : 0,
      };
    }
    return [Math.round(p.x), Math.round(p.y)];
  });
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
  window.yanshiStats.commitShapeCalls = (window.yanshiStats.commitShapeCalls || 0) + 1;
  const color = colorCss();
  const size = Number($("size").value);
  const smooth = smoothEnabled();
  if (state.tool === "brush") {
    if (state.points.length < 2) return;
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
          size: size,
          smooth: smooth,
          dry_brush: inkLoadDryBrushFactor(),
          color_to: duo ? colorToCss() : (inkLoadState.tipDip ? tipDipPaleCss($("color") ? $("color").value : "#1a1917") : undefined),
          color: color,
        },
        "落笔（" + brushName + "）",
      );
      drainInkAfterStroke(controlPoints, size);
      liveStroke = null;
      liveStrokeClosed = true;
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

const TOOL_ICONS = {
  brush: '<path d="M4 20l3-1 9-9-2-2-9 9z"/><path d="M15 8l3-3 2 2-3 3z"/>',
  annotate: '<path d="M12 3l5 5-6 6-2-2z"/><path d="M9 14l-4 7 7-4"/><circle cx="18" cy="6" r="2"/>',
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
  smart_select: '<path d="M5 19L15 9"/><path d="M15 4v3"/><path d="M19 8h-3"/><path d="M18 5l-1.5 1.5"/><path d="M12 5l1.5 1.5"/>',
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
  { tool: "smart_select", label: "智能选区", key: "w" },
  { id: "clearSelection", label: "清除选区", key: "d", icon: "clearSelection" },
  { tool: "text", label: "文本", key: "t" },
  { tool: "medium_dab", label: "介质", key: "" },
  { tool: "annotate", label: "标注", key: "n" },
  { tool: "anchor", label: "锚点", key: "k" },
  { tool: "mask_rect", label: "矩形蒙版", key: "" },
  { tool: "mask_ellipse", label: "椭圆蒙版", key: "" },
  { tool: "mask_linear_gradient", label: "线性渐变蒙版", key: "" },
  { tool: "mask_radial_gradient", label: "径向渐变蒙版", key: "" },
  { tool: "mask_paint", label: "蒙版画笔", key: "" },
  { tool: "mask_erase", label: "蒙版擦除", key: "" },
  { id: "fillLayer", label: "填充图层", key: "g", icon: "fillLayer" },
];
function setupCanvasOpsMenu() {
  const sel = document.getElementById("canvasOps");
  if (!sel || sel.dataset.bound === "1") return;
  sel.dataset.bound = "1";
  sel.addEventListener("change", async () => {
    const op = sel.value;
    sel.value = "";
    if (!op) return;
    try {
      if (op === "flip_h") {
        await callTool("flip_canvas", { axis: "horizontal" });
      } else if (op === "flip_v") {
        await callTool("flip_canvas", { axis: "vertical" });
      } else if (op === "rotate_90" || op === "rotate_180" || op === "rotate_270") {
        const angle = Number(op.split("_")[1]);
        await callTool("rotate_canvas", { angle });
      } else if (op === "crop") {
        const raw = window.prompt("裁剪画布 x,y,width,height（像素）：", `0,0,${state.width},${state.height}`);
        if (!raw) return;
        const nums = raw.split(",").map((s) => Number(s.trim()));
        if (nums.length !== 4 || nums.some((n) => !Number.isFinite(n))) return;
        await callTool("crop_canvas", { x: nums[0], y: nums[1], width: nums[2], height: nums[3] });
      } else if (op === "scale") {
        const raw = window.prompt("缩放画布 width,height（像素）：", `${state.width},${state.height}`);
        if (!raw) return;
        const nums = raw.split(",").map((s) => Number(s.trim()));
        if (nums.length !== 2 || nums.some((n) => !Number.isFinite(n) || n <= 0)) return;
        await callTool("scale_canvas", { width: Math.round(nums[0]), height: Math.round(nums[1]) });
      } else if (op === "extend") {
        const raw = window.prompt("扩展画布边距 top,right,bottom,left（像素）：", "64,64,64,64");
        if (!raw) return;
        const nums = raw.split(",").map((s) => Number(s.trim()));
        if (nums.length !== 4 || nums.some((n) => !Number.isFinite(n))) return;
        await callTool("extend_canvas", { top: nums[0], right: nums[1], bottom: nums[2], left: nums[3] });
      } else if (op === "transform_sel") {
        const raw = window.prompt("平移当前选区 dx,dy（像素）：", "0,0");
        if (!raw) return;
        const nums = raw.split(",").map((s) => Number(s.trim()));
        if (nums.length !== 2 || nums.some((n) => !Number.isFinite(n))) return;
        await callTool("transform_selection", { selection_id: "latest", dx: nums[0], dy: nums[1] });
        await refreshSelectionHint();
      }
    } catch (error) {
      log("画布/选区操作失败：" + (error && error.message ? error.message : String(error)), "#c33");
    }
  });
}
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
  setupCanvasOpsMenu();
}
renderToolStrip();

const PANEL_STORE = "yanshi.panels";
const panels = { rail: false, dockers: false, zen: false };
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
    if (isTextInputTarget(event.target)) return;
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

async function refreshBrushOptions() {
  window.__brushRefresh = window.__brushRefresh || { entered: 0, exited: 0 };
  window.__brushRefresh.entered += 1;
  try {
  const select = $("brush");
  if (!select) return;
  try {
    let listed = null;
    try {
      listed = await Promise.race([
        callTool("list_assets", { kind: "brush" }, { refresh: false }),
        new Promise((resolve) => setTimeout(() => resolve(null), 1500)),
      ]);
    } catch (error) {
      console.warn("离线：list_assets 调用失败", error);
    }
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
      const group = order.includes(asset.category) ? asset.category : "其他";
      if (!groups.has(group)) {
        const optgroup = document.createElement("optgroup");
        optgroup.label = group;
        groups.set(group, optgroup);
      }
      const option = document.createElement("option");
      option.value = name;
      option.textContent = name + (asset.source === "cache" ? "（导入的）" : "");
      groups.get(group).appendChild(option);
    }
    for (const group of order) {
      if (groups.has(group)) select.appendChild(groups.get(group));
    }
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

const brushPreviewCache = new Map();
let brushPreviewIndex = null;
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
  if (search) {
    search.addEventListener("input", () => {
      setOpen(true);            // 打开面板（`setOpen` 自己会去拉列表并渲染 ✓）
      renderBrushLibrary();     // 再渲染一次，确保过滤后的列表立刻可见 ✓
    });
  }
  window.yanshiBrushLibrary = { render: renderBrushLibrary, setOpen };

if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("/service-worker.js").catch(() => undefined);

  const checkSwUpdate = async () => {
    try {
      if (typeof navigator.onLine !== "undefined" && !navigator.onLine) return;
      const reg = await navigator.serviceWorker.getRegistration();
      if (!reg) return;
      await reg.update();
    } catch (e) {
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

async function refreshBrushPreview() {
  try {
    return await refreshBrushPreviewInner();
  } catch (error) {
    const hint = $("brushPreviewHint");
    if (hint) hint.textContent = uiText("预览没拉到：" + String(error).slice(0, 60));
    return false;
  }
}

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
    outboxEntries() { return outboxAll(); },
    flushOutbox() { return flushOutbox(); },
    refreshOutbox() { return refreshOutboxBadge(); },
    discardOutbox() { return outboxDiscardDoc(state.docId); },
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
        points: (state.points || []).length,
        dragging: state.dragging === undefined ? null : state.dragging,
        duoTone: !!($("duoTone") || {}).checked,
        colorTo: ($("colorTo") || {}).value || null,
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
    kernelStats() {
      if (!state.kernel || typeof state.kernel.stats_json !== "function") return null;
      try {
        return JSON.parse(state.kernel.stats_json());
      } catch (error) {
        return { error: String(error).slice(0, 120) };
      }
    },
    setColor(css) {
      const input = $("color");
      if (!input) return false;
      input.value = css;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    },
    setSize(pixels) {
      const input = $("size");
      if (!input) return false;
      input.value = String(pixels);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    },
    setOpacity(value) {
      const input = $("strokeOpacity");
      if (!input) return false;
      input.value = String(value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    },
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
    applyBrushFilter() {
      return applyBrushFilter();
    },
    wipeInk(minFloor) { return wipeInk(minFloor); },
    dipInk() { return dipInk(); },
    getInkLoadState() { return { bellyInk: inkLoadState.bellyInk, infinite: inkLoadState.infinite, tipDip: inkLoadState.tipDip, phase: inkLoadPhase() }; },
    toggleTipDip() { return toggleTipDip(); },
    calibrateTiltZero() { return calibrateTiltZero(); },
    resetTiltZero() { return resetTiltZero(); },
    loadBrushes() {
      return refreshBrushOptions();
    },
    previewBrush() {
      return refreshBrushPreview();
    },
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
    scheduleBrushPreview() {
      scheduleBrushPreview();
    },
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

const TOOL_BY_KEY = new Map(TOOL_DEFS.filter((d) => d.key).map((d) => [d.key, d]));
window.addEventListener("keydown", (event) => {
  if (isTextInputTarget(event.target)) return;
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  const def = TOOL_BY_KEY.get(event.key.toLowerCase());
  if (!def) return;
  const selector = def.tool ? `button[data-tool="${def.tool}"]` : `#${def.id}`;
  const button = document.querySelector(selector);
  if (!button) return;
  event.preventDefault();
  button.click();
});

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
    panState = null;
    updatePanCursor();
  });
}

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

updateUndoStatus();
{
  const strengthSelect = $("medium");
  if (strengthSelect) {
    strengthSelect.addEventListener("change", syncStrengthLabel);
    syncStrengthLabel();
  }
}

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
    for (const atom of atoms.slice(0, 20)) {
      log(`  seq=${atom.seq} kind=${atom.kind} ts=${atom.timestamp || ""}`);
    }
    if (atoms.length > 20) log(`  ...还有 ${atoms.length - 20} 个版本`);
  });

  const gradBlend = $("gradBlend");
  if (gradBlend) {
    gradBlend.addEventListener("click", async () => {
      const fromHex = ($("gradFrom") || {}).value || "#ffffff";
      const toHex = ($("gradTo") || {}).value || "#000000";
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
setupInkLoadControls();
initQuickPanel();

function triggerPngDownload(href, docId, revokeObjectUrl) {
  const link = document.createElement("a");
  link.href = href;
  link.download = (docId || "yanshi") + ".png";
  document.body.appendChild(link);
  link.click();
  link.remove();
  if (revokeObjectUrl) setTimeout(() => URL.revokeObjectURL(href), 10000);
}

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
  const composed = { canvas, tiles };
  composed.then = (resolve) => {
    requestRepaint();
    if (typeof resolve === "function") resolve({ canvas, tiles });
    return undefined;
  };
  return composed;
}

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
  if (!state.docSize) return;
  const fit = (state.displayScale && state.zoom)
    ? (state.displayScale / state.zoom)
    : (state.displayScale || 1);
  state.zoom = 1 / Math.max(0.0001, fit);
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
  void withBusyIndicator("正在导入 " + file.name + "…", () => importLocalImage(file))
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
function uiText(src) {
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
function dbGroupNameEn(name) {
  return name.replace(" · 减淡加深", " \u00b7 Dodge and burn");
}
function dbNoneEn(value) {
  return value === "无" ? "none" : value;
}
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
  var withMark = imp.filter(function (t) { return /L\w+_|\u00d7\d|\d{3,}\u00d7/.test(t); }).length;
  return { total: rows.length, importRows: imp.length, bareRows: bare.length,
           samplesWithMark: withMark, samples: imp.slice(0, 3) };
};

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

window.yanshiGpuQuantizeCpu = (pixels) => quantizeOnCpu(pixels);

window.yanshiKernelQuantize = (() => {
  const mod = (typeof window !== "undefined" && window.__yanshiWasmModule) || null;
  const exported = mod && mod.quantize_reference_rgba;
  if (typeof exported !== "function") return null;
  return (pixels) => exported(pixels);
})();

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


// === UX Enhancements: brush cursor preview, pinch-zoom/pan, drag-drop import, beforeunload guard, ? shortcuts modal ===
(() => {
  // 1) Surface any deferred PWA install error
  if (window.__pwaInstallError) {
    stageNotice("离线本地引擎初始化失败，部分离线功能不可用：" + String(window.__pwaInstallError).slice(0, 120), true);
  }

  // 2) Restore sessionStorage token if URL didn't supply one
  if (!state.token) {
    try {
      const saved = sessionStorage.getItem("yanshi.token." + (state.docId || "default"));
      if (saved) state.token = saved;
    } catch (_) {}
  }

  // 3) Live brush circle cursor preview
  const cursorEl = document.createElement("div");
  cursorEl.className = "yanshi-brush-cursor";
  document.body.appendChild(cursorEl);
  const BRUSH_CURSOR_TOOLS = new Set(["brush", "eraser", "medium_dab", "smudge"]);
  const updateBrushCursor = (ev) => {
    if (!BRUSH_CURSOR_TOOLS.has(state.tool) || spaceHeld || ev.pointerType === "touch") {
      cursorEl.style.display = "none";
      return;
    }
    const sizeInput = $("size");
    const brushPx = Math.max(2, Number(sizeInput && sizeInput.value) || 12);
    const zoom = Number(state.zoom) || 1;
    const diameter = Math.max(4, Math.min(512, brushPx * zoom));
    cursorEl.style.width = diameter + "px";
    cursorEl.style.height = diameter + "px";
    cursorEl.style.left = ev.clientX + "px";
    cursorEl.style.top = ev.clientY + "px";
    cursorEl.style.display = "block";
  };
  if (typeof board !== "undefined" && board) {
    board.addEventListener("pointermove", updateBrushCursor, { passive: true });
    board.addEventListener("pointerleave", () => { cursorEl.style.display = "none"; });
  }

  // 4) Two-finger pinch-zoom & pan on touchscreens
  const activeTouches = new Map();
  let pinchStart = null;
  if (typeof board !== "undefined" && board) {
    board.addEventListener("pointerdown", (ev) => {
      if (ev.pointerType !== "touch") return;
      activeTouches.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
      if (activeTouches.size === 2) {
        const pts = [...activeTouches.values()];
        const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
        pinchStart = {
          dist,
          zoom: Number(state.zoom) || 1,
          midX: (pts[0].x + pts[1].x) * 0.5,
          midY: (pts[0].y + pts[1].y) * 0.5,
          vpX: state.viewport ? Number(state.viewport.x) || 0 : 0,
          vpY: state.viewport ? Number(state.viewport.y) || 0 : 0,
        };
      }
    }, { capture: true, passive: true });
    board.addEventListener("pointermove", (ev) => {
      if (ev.pointerType !== "touch" || !activeTouches.has(ev.pointerId)) return;
      activeTouches.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
      if (activeTouches.size === 2 && pinchStart && state.docSize) {
        const pts = [...activeTouches.values()];
        const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
        const midX = (pts[0].x + pts[1].x) * 0.5;
        const midY = (pts[0].y + pts[1].y) * 0.5;
        state.zoom = Math.max(0.1, Math.min(16, pinchStart.zoom * (dist / pinchStart.dist)));
        if (state.viewport) {
          const rect = board.getBoundingClientRect();
          const perPx = state.viewport.w / Math.max(1, rect.width);
          state.viewport.x = pinchStart.vpX - (midX - pinchStart.midX) * perPx;
          state.viewport.y = pinchStart.vpY - (midY - pinchStart.midY) * perPx;
        }
        clampViewport();
        renderViewport();
      }
    }, { capture: true, passive: true });
    const endTouch = (ev) => {
      if (ev.pointerType !== "touch") return;
      activeTouches.delete(ev.pointerId);
      if (activeTouches.size < 2) pinchStart = null;
    };
    board.addEventListener("pointerup", endTouch, { capture: true, passive: true });
    board.addEventListener("pointercancel", endTouch, { capture: true, passive: true });
  }

  // 5) Drag-and-drop file import onto canvas
  const dropOverlay = document.createElement("div");
  dropOverlay.className = "yanshi-drop-overlay";
  dropOverlay.textContent = uiText("松开鼠标即可导入图片 / PSD / SVG 到当前文档");
  document.body.appendChild(dropOverlay);
  let dragDepth = 0;
  window.addEventListener("dragenter", (ev) => {
    if (!ev.dataTransfer || !Array.from(ev.dataTransfer.types || []).includes("Files")) return;
    ev.preventDefault();
    dragDepth += 1;
    dropOverlay.style.display = "flex";
  });
  window.addEventListener("dragover", (ev) => {
    if (!ev.dataTransfer || !Array.from(ev.dataTransfer.types || []).includes("Files")) return;
    ev.preventDefault();
  });
  window.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) dropOverlay.style.display = "none";
  });
  window.addEventListener("drop", (ev) => {
    dragDepth = 0;
    dropOverlay.style.display = "none";
    const files = ev.dataTransfer && ev.dataTransfer.files;
    if (!files || !files.length) return;
    ev.preventDefault();
    const file = files[0];
    void withBusyIndicator("正在导入 " + file.name + "…", () => importLocalImage(file))
      .catch((error) => log("拖拽导入失败：" + String((error && error.message) || error), "#c33"));
  });

  // 6) Unsaved/queued work beforeunload guard
  window.addEventListener("beforeunload", (ev) => {
    const outboxEl = $("outbox");
    const outboxState = outboxEl ? outboxEl.getAttribute("data-state") : "saved";
    if (__busyCount > 0 || (outboxState && outboxState !== "saved")) {
      ev.preventDefault();
      ev.returnValue = "";
    }
  });

  // 7) Accessible '?' keyboard shortcuts modal with Escape & backdrop close
  let shortcutsBackdrop = null;
  function closeShortcutsModal() {
    if (!shortcutsBackdrop) return;
    shortcutsBackdrop.remove();
    shortcutsBackdrop = null;
  }
  function openShortcutsModal() {
    if (shortcutsBackdrop) { closeShortcutsModal(); return; }
    const backdrop = document.createElement("div");
    backdrop.className = "yanshi-modal-backdrop";
    backdrop.setAttribute("role", "dialog");
    backdrop.setAttribute("aria-modal", "true");
    const box = document.createElement("div");
    box.className = "yanshi-modal";
    const h3 = document.createElement("h3");
    h3.textContent = "键盘快捷键";
    const grid = document.createElement("div");
    grid.className = "yanshi-shortcuts-grid";
    const items = [
      ["Space + 拖动", "平移画布"],
      ["+ / - / 0", "放大 / 缩小 / 复位 100%"],
      ["Ctrl/Cmd + Z", "撤销"],
      ["Ctrl/Cmd + Shift + Z", "重做"],
      ["Ctrl/Cmd + S", "检查自动落盘状态"],
      ["?", "打开 / 关闭此快捷键帮助"],
      ["Esc", "关闭当前弹窗或浮层"],
    ];
    for (const def of (typeof TOOL_DEFS !== "undefined" ? TOOL_DEFS : [])) {
      if (def.key) items.push([def.key.toUpperCase(), def.label || def.tool || def.id]);
    }
    for (const [k, desc] of items) {
      const kbd = document.createElement("kbd");
      kbd.textContent = k;
      const span = document.createElement("span");
      span.textContent = desc;
      grid.append(kbd, span);
    }
    const actions = document.createElement("div");
    actions.className = "yanshi-modal-actions";
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.textContent = "关闭 (Esc)";
    closeBtn.addEventListener("click", closeShortcutsModal);
    actions.appendChild(closeBtn);
    box.append(h3, grid, actions);
    backdrop.appendChild(box);
    backdrop.addEventListener("pointerdown", (ev) => {
      if (ev.target === backdrop) closeShortcutsModal();
    });
    document.body.appendChild(backdrop);
    shortcutsBackdrop = backdrop;
    closeBtn.focus();
  }
  window.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && shortcutsBackdrop) {
      ev.preventDefault();
      closeShortcutsModal();
      return;
    }
    if (isTextInputTarget(ev.target) || ev.ctrlKey || ev.metaKey || ev.altKey) return;
    if (ev.key === "?") {
      ev.preventDefault();
      openShortcutsModal();
    }
  });
})();
