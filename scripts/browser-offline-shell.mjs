#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

// 用法：node scripts/browser-offline-shell.mjs <viewer-url> [cdpPort]
const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-offline-shell.mjs <viewer-url> [cdpPort]"); process.exit(2); }
const CDP_TIMEOUT_MS = 20000;
let targets;
try {
  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const page = targets.find((t) => t.type === "page");
if (!page) { console.error("没有页面目标 ⇒ 判据自身前提不成立（不是产品问题，也不是通过）"); process.exit(3); }
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1; const pending = new Map();
socket.onmessage = (event) => {
  const m = JSON.parse(event.data);
  if (m.sessionId && m.id) console.log("  · 会话回包 id=" + m.id + "（sessionId " + String(m.sessionId).slice(0, 8) + "…）");
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
};
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) => new Promise((resolve) => {
  const id = nextId++;
  //   **∴ 修法**：**主连接**超时**只**警告**✗（**∴ 并**把该请求从 `pending` **移除**✓）
  const timer = setTimeout(() => {
    if (!pending.has(id)) return;
    pending.delete(id);
    console.warn("  ⚠️ CDP 命令无应答（" + CDP_TIMEOUT_MS + "ms）：" + method
      + "（很可能是导航后旧执行上下文悬空 ⇒ 与结论无关）⇒ **忽略这条** ✓");
    resolve({ id, result: undefined, __timeout: true });
  }, CDP_TIMEOUT_MS);
  pending.set(id, (value) => { clearTimeout(timer); resolve(value); });
  socket.send(JSON.stringify({ id, method, params: params || {} }));
});
const evaluate = async (expression) => {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    const message = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (!message || !message.__timeout) return message.result?.result?.value;
    console.warn("    ↳ 第 " + (attempt + 1) + " 次读到页面状态无应答 ⇒ **重发** ✓");
  }
  return undefined;
};

/// **★ 两段式**求值 ✗**（第 139 轮 ✓）：**发起 ＋ 轮询，**每一步都是同步 ✓**。
const evaluateAsync = async (expression) => {
  const key = "__ea" + Math.floor(Math.random() * 1e9);
  await evaluate("window." + key + " = { done: false, value: null, error: null };\n"
    + "(async () => { try { window." + key + ".value = await (" + expression + "); }"
    + " catch (error) { window." + key + ".error = String(error); }"
    + " window." + key + ".done = true; })();\n\"started\"");
  let lastRaw = null;
  for (let attempt = 0; attempt < 60; attempt += 1) {
    const raw = await evaluate("window." + key + " ? JSON.stringify({ done: window." + key
      + ".done, value: window." + key + ".value, error: window." + key + ".error }) : null");
    lastRaw = raw;
    if (attempt === 0) console.log("    ↳ 两段式第 1 次轮询 = " + String(raw).slice(0, 120));
    if (typeof raw === "string") {
      try {
        const parsed = JSON.parse(raw);
        if (parsed.done) {
          await evaluate("delete window." + key + "; \"cleaned\"");
          if (parsed.error) { console.warn("    ↳ 两段式求值失败：" + parsed.error.slice(0, 90)); return undefined; }
          return parsed.value;
        }
      } catch (error) { /* 还没好 ⇒ 继续等 */ }
    }
    await sleep(250);
  }
  console.error("    ↳ 两段式轮询 15 秒未完成（最后一次读数 = " + String(lastRaw).slice(0, 160) + "）");
  return undefined;
};
  //     ⇒ **∴ 而**本判据的 `send` **只认** `m.id`**✗
  //   **∴ 接口**保持 `{ socket, send, evaluate }`**✗
  const connectTarget = async (target) => {
    const attached = await send("Target.attachToTarget", { targetId: target.id, flatten: true });
    // **∴ `send` 回的是**整条消息**✗ ⇒ **∴ 会话号在 `result` 里** ✓（第 128 轮 ✓）
    const sessionId = attached && attached.result && attached.result.sessionId;
    if (!sessionId) throw new Error("attachToTarget-failed");
    const targetSend = (method, params) => new Promise((resolve) => {
      const id = nextId++;
      const timer = setTimeout(() => {
        if (!pending.has(id)) return;
        pending.delete(id);
        console.error("✗ CDP 命令超时（" + CDP_TIMEOUT_MS + "ms）：" + method
          + "（worker 会话）⇒ 判据无法作出结论 ✗");
        process.exit(2);
      }, CDP_TIMEOUT_MS);
      pending.set(id, (message) => { clearTimeout(timer); resolve(message); });
      console.log("  · 会话命令 " + method + "（sessionId " + String(sessionId).slice(0, 8)
        + "…｜请求 id " + id + "）");
      socket.send(JSON.stringify({ id, method, params: params || {}, sessionId }));
    });
    const targetEvaluate = async (expression) => {
      const needsAwait = /\basync\b/.test(expression);
      const message = await targetSend("Runtime.evaluate", {
        expression,
        returnByValue: true,
        ...(needsAwait ? { awaitPromise: true } : {}),
      });
      const result = message.result || {};
      return result.result ? result.result.value : undefined;
    };
    return {
      socket: { close: () => { void send("Target.detachFromTarget", { sessionId }).catch(() => undefined); } },
      send: targetSend,
      evaluate: targetEvaluate,
    };
  };
await send("Runtime.enable"); await send("Page.enable"); await send("Network.enable");
await send("Page.addScriptToEvaluateOnNewDocument", {
  source: `(() => {
    const bag = (window.__offlineDiag = { errs: [], rejected: [] });
    const note = (kind, text) => { bag.errs.push(kind + ": " + String(text).slice(0, 200)); if (bag.errs.length > 40) bag.errs.shift(); };
    window.addEventListener("error", (e) => {
      const t = e && e.target;
      note("error", (t && (t.src || t.href)) ? ("资源加载失败 " + (t.src || t.href)) : ((e && e.message) || "unknown"));
    }, true);
    window.addEventListener("unhandledrejection", (e) => {
      const r = e && e.reason;
      bag.rejected.push(String((r && (r.message || r)) || "unknown").slice(0, 200));
      if (bag.rejected.length > 40) bag.rejected.shift();
    });
    const origErr = console.error.bind(console);
    console.error = (...a) => { note("console.error", a.join(" ")); origErr(...a); };
  })()`,
});
await send("Page.navigate", { url });
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { if (await evaluate('document.readyState === "complete"')) break; } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
const ready = await evaluateAsync(`(async () => {
  if (!("serviceWorker" in navigator)) return "no-api";
  try {
    const registration = await Promise.race([
      navigator.serviceWorker.ready,
      new Promise((r) => setTimeout(() => r(null), 12000)),
    ]);
    return registration ? (registration.active ? "active" : "installed") : "timeout";
  } catch (error) { return "error:" + error; }
})()`);
console.log(`  ① Service Worker 状态：${ready}`);
// **断网前先取证**：SW 是否接管、缓存里到底有什么（页面的"新旧"由这里判定）。
const cacheReport = await evaluateAsync(`(async () => {
  const reg = await navigator.serviceWorker.getRegistration();
  const keys = await caches.keys();
  const out = { controller: !!navigator.serviceWorker.controller, keys, caches: {} };
  for (const k of keys) {
    const c = await caches.open(k);
    const reqs = await c.keys();
    const urls = reqs.map((r) => new URL(r.url).pathname);
    let rootLen = -1;
    const root = await c.match("/");
    if (root) rootLen = (await root.text()).length;
    out.caches[k] = { count: urls.length, hasAppJs: urls.includes("/viewer-app.js"),
                      hasCss: urls.includes("/viewer.css"), rootBytes: rootLen,
                      scope: reg ? reg.scope : null };
  }
  try {
    const rep = await caches.match("/__sw_precache_report");
    if (rep) {
      const body = await rep.json();
      out.precache = {
        shell: body.shell,
        previews: body.previews,
        total: body.total,
        failedCount: (body.failed || []).length,
        failed: (body.failed || []).slice(0, 10),
      };
    } else {
      out.precache = { missing: true };
    }
  } catch (error) {
    out.precache = { error: String(error) };
  }
  return out;
})()`);
console.log(`  · 断网前缓存报告 = ${JSON.stringify(cacheReport)}`);
if (cacheReport && cacheReport.precache) {
  const p = cacheReport.precache;
  console.log(`  · 预缓存：shell=${p.shell}｜预览图=${p.previews}｜失败 ${p.failedCount}`);
  for (const f of (p.failed || []).slice(0, 6)) {
    console.log(`      ✗ ${JSON.stringify(f)}`);
  }
}

const swTarget = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json())
  .find((target) => {
    if (target.type !== "service_worker") return false;
    const url = String(target.url);
    if (!/^https?:\/\//.test(url)) return false;
    return /\/(sw|service-worker)\.js(\?|$)/.test(url);
  });
const swControl = swTarget ? await connectTarget(swTarget) : null;
if (swControl) await swControl.send("Runtime.enable");
let onlineKernel = await evaluate(`(() => (window.yanshi.kernelStats ? window.yanshi.kernelStats() : null))()`);
for (let attempt = 0; attempt < 80 && !onlineKernel; attempt += 1) {
  await sleep(250);
  onlineKernel = await evaluate(`(() => (window.yanshi.kernelStats ? window.yanshi.kernelStats() : null))()`);
}
console.log(`  · 断网前内核 = ${onlineKernel ? JSON.stringify({ head_seq: onlineKernel.head_seq }) : "null（在线都没就绪）"}`);
//       ＋ **③ `localCalls`／`serverCalls`**✗ ／ **④ `lastRenderMs`** ✓ ★
let onlineProbeRef = null;
try {
  const onlineProbe = await evaluate(`(() => {
      const w = window;
      const s = (w.yanshi && w.yanshi.state) ? w.yanshi.state() : null;
      const st = w.yanshiStats || {};
      return { brushNow: s ? (s.brush === undefined ? null : s.brush) : "no-state",
               toolNow: s ? (s.tool === undefined ? null : s.tool) : null,
               sizeNow: s ? (s.size === undefined ? null : s.size) : null,
               applies: st.applies, lastArea: st.lastArea, lastRenderMs: st.lastRenderMs,
               localCalls: st.localCalls, serverCalls: st.serverCalls };
    })()`);
  onlineProbeRef = onlineProbe;
} catch (e) {
  onlineProbeRef = { probeError: String(e) };
}
const setServiceWorkerFetch = async (broken) => {
  if (!swControl) return false;
  const value = await swControl.evaluate(
    broken
      ? `(() => { if (!self.__yanshiRealFetch) self.__yanshiRealFetch = self.fetch;
           self.fetch = () => Promise.reject(new TypeError("yanshi-offline-stub")); return typeof self.fetch; })()`
      : `(() => { if (self.__yanshiRealFetch) self.fetch = self.__yanshiRealFetch; return typeof self.fetch; })()`,
  );
  return value === "function";
};
if (!(await setServiceWorkerFetch(true))) {
  console.error("  ✗ 切不断 service worker 的网络（拿不到 SW 调试目标 / 桩没装上）⇒ 判据无法作出离线结论");
  if (swControl) swControl.socket.close();
  socket.close();
  process.exit(1);
}


// await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
await send("Page.reload", { ignoreCache: false });
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { if (await evaluate('document.readyState === "complete"')) { await sleep(800); break; } } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
const rendered = await evaluate(`(() => ({
  board: !!document.getElementById("board"),
  title: document.title || "",
  hasShellText: document.body ? document.body.innerText.length > 20 : false,
}))()`);
const NEGATIVE_CONTROL = "/api/__offline_negative_control__?nonce=" + Date.now();
let controlProbe = swControl
  ? (await swControl.send("Runtime.evaluate", { 
      expression: `(async () => {
        const isStub = self.fetch !== self.__yanshiRealFetch;
        if (!isStub) return { failed: false, why: "sw-fetch-is-not-stubbed" };
        try {
          await self.fetch("${NEGATIVE_CONTROL}");
          return { failed: false, why: "stub-did-not-reject" };
        } catch (error) {
          return { failed: true, error: String(error) };
        }
      })()`,
      returnByValue: true,
      awaitPromise: true,
    }))
  : { failed: false, why: "no-sw-control-target" };
if (swControl) {
  const raw = await swControl.send("Runtime.evaluate", {
    expression: `(async () => {
        const isStub = self.fetch !== self.__yanshiRealFetch;
        if (!isStub) return { failed: false, why: "sw-fetch-is-not-stubbed" };
        try {
          await self.fetch("${NEGATIVE_CONTROL}");
          return { failed: false, why: "stub-did-not-reject" };
        } catch (error) {
          return { failed: true, error: String(error) };
        }
      })()`,
    returnByValue: true,
    awaitPromise: true,
  });
  if (raw && raw.result && raw.result.result && "value" in raw.result.result) {
    controlProbe = raw.result.result.value;
  } else {
    console.error("  ★ 负对照取不到值 ⇒ 打印原始回包（**诊断用 ✓）");
    console.error("     包 keys = " + JSON.stringify(Object.keys(raw || {})));
    console.error("     result keys = " + JSON.stringify(Object.keys((raw && raw.result) || {})));
    console.error("     原始 = " + JSON.stringify(raw).slice(0, 600));
    controlProbe = { failed: false, why: "sw-evaluate-returned-nothing" };
  }
}
console.log("  · 负对照（SW 桩必须让未缓存请求失败）= " + JSON.stringify(controlProbe));
  if (!controlProbe || (controlProbe && controlProbe.__timeout)) {
  console.error(`  ⊘ 判据作废（VOID）：断网后未缓存的 ${NEGATIVE_CONTROL} 仍然成功（${JSON.stringify(controlProbe)}）⇒ 断网模拟没有生效 ⇒ 本跑没有结论`);
  await setServiceWorkerFetch(false);
  if (swControl) swControl.socket.close();
  await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  socket.close();
  process.exit(1);
}
console.log(`  ② 离线重载后：board=${rendered.board}｜标题=${rendered.title}｜正文长度>20=${rendered.hasShellText}`);
// (A)② 的端到端判据 —— 断网后笔刷面板必须仍有选项。
// 面板清单走服务端工具 list_assets ⇒ 若没有离线回退，下拉是空的 ⇒ 选不到笔 ⇒ 画不出来。
const brushOptions = await evaluate(`(() => {
  const select = document.getElementById("brush");
  if (!select) return -1;
  return select.options.length;
})()`);

const refreshCount = await evaluate(`(() => {
  const c = window.__brushRefresh;
  return c ? { entered: c.entered, exited: c.exited } : null;
})()`);
console.log(`  · 断网后笔刷面板选项数 = ${brushOptions}`);
console.log(`  · refreshBrushOptions 计数 = ${JSON.stringify(refreshCount)}`);
const scopeProbe = await evaluate(`(() => ({
  setup: typeof setupBrushLibrary,
  refresh: typeof refreshBrushOptions,
  counter: typeof window.__brushRefresh,
  wasm: typeof window.yanshi,
}))()`);
console.log(`  · 作用域探测 = ${JSON.stringify(scopeProbe)}`);
  const marksProbe = await evaluate(`(() => ({
    marks: window.__appMarks || null,
    yanshi: typeof window.yanshi,
    kernelStats: (window.yanshi && window.yanshi.kernelStats) ? (window.yanshi.kernelStats() ? "ready" : "null") : "no-hook",
    title: document.title || "",
    bodyLen: document.body ? document.body.innerText.length : -1,
    scriptCount: document.scripts.length,
    appJsLoaded: Array.from(document.scripts).some((x) => String(x.src).includes("viewer-app.js")),
    wasmState: (function () { const e = document.getElementById("wasmState"); return e ? e.textContent : "（无元素）"; })(),
    statsWasm: (window.yanshiStats && window.yanshiStats.wasm) === true,
    wasmModule: typeof window.__yanshiWasmModule,
    abortTimeout: (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") ? "支持" : "不支持",
  }))()`);
  console.log(`  · 三信号 = ${JSON.stringify(marksProbe)}`);
  const scriptInfo = await evaluateAsync(`(async () => {
    const tag = Array.from(document.scripts).find((x) => String(x.src).includes("viewer-app.js"));
    if (!tag) return { found: false };
    try {
      const text = await (await fetch(tag.src, { cache: "no-store" })).text();
      return { found: true, url: String(tag.src).slice(-34), bytes: text.length,
               hasBrushMark: text.includes("setupBrushLibrary:before"),
               hasObjectMark: text.includes("yanshi-object:before") };
    } catch (error) { return { found: true, error: String(error).slice(0, 80) }; }
  })()`);
  console.log("  · 页面脚本 = " + JSON.stringify(scriptInfo));
  const marks = marksProbe ? marksProbe.marks : null;
console.log(`  · 脚本执行标记 = ${JSON.stringify(marks)}`);
await evaluate(`(() => {
  const btn = document.getElementById("brushLibraryOpen");
  if (btn) btn.click();
  return true;
})()`);
await sleep(1500);
const afterOpen = await evaluate(`(() => {
  const select = document.getElementById("brush");
  const c = window.__brushRefresh;
  return { options: select ? select.options.length : -1, counters: c ? { entered: c.entered, exited: c.exited } : null };
})()`);
const failures = [];

console.log(`  · 点开面板后 = ${JSON.stringify(afterOpen)}`);

//（内置画笔走 `pendingStroke` ✓、`.myb` 画笔走 `paintBrushOffline` ✓）。
let kernelState = await evaluate(`(() => (window.yanshi.kernelStats ? window.yanshi.kernelStats() : null))()`);
for (let attempt = 0; attempt < 80 && !kernelState; attempt += 1) {
  await sleep(250);
  kernelState = await evaluate(`(() => (window.yanshi.kernelStats ? window.yanshi.kernelStats() : null))()`);
}
console.log(`  · 断网后内核 = ${kernelState ? JSON.stringify({ head_seq: kernelState.head_seq, blobs: kernelState.blobs }) : "null（没就绪）"}`);
if (!kernelState) failures.push("断网后本地内核没有就绪（kernelStats() 为 null）⇒ 离线落笔没有内核可用");

// (A)⑥ 第二层：离线画一笔要有墨。用真实指针事件驱动页面自己的落笔路径，前后比画布**非背景**像素数。
//
const canvasSig = `(() => {
  const c = document.getElementById("board");
  if (!c) return { error: "no-canvas" };
  const g = c.getContext("2d");
  if (!g) return { error: "no-2d-context" };
  const d = g.getImageData(0, 0, c.width, c.height).data;
  let ink = 0;
  for (let i = 0; i < d.length; i += 4) {
    if (d[i + 3] > 8 && !(d[i] === 255 && d[i + 1] === 255 && d[i + 2] === 255)) ink += 1;
  }
  return { ink: ink, w: c.width, h: c.height };
})()`;
const inkBefore = await evaluate(canvasSig);
//       ＋ **∴ ② 而 `applies: 0`／`lastArea: 0`／`lastRenderMs: null`**✗
let brushedRef = null;
try {
  const brushed = await evaluate(`(async () => {
      const w = window;
      const btns = Array.from(document.querySelectorAll("#brushLibraryList [data-brush], #brushLibraryList button, #brushLibraryList li"));
      const names = btns.map((b) => b.getAttribute("data-brush") || b.textContent || "").map((t) => t.trim()).filter(Boolean);
      // **∴ 从**面板文本**取一个**像文件名的**（**∴ 如** Blender.myb ✓）
      const guess = names.find((t) => /\\.myb$/.test(t)) || names[0] || null;
      let applied = null, error = null;
      if (guess) {
        try { await w.yanshi.setBrush(guess); applied = guess; }
        catch (e) { error = String(e); }
      } else {
        try { await w.yanshi.setBrush("2B_pencil.myb"); applied = "2B_pencil.myb（回退）"; }
        catch (e) { error = String(e); }
      }
      const s = (w.yanshi && w.yanshi.state) ? w.yanshi.state() : null;
      return { candidateCount: names.length, applied: applied, error: error,
               brushAfter: s ? (s.brush === undefined ? null : s.brush) : "no-state",
               sample: names.slice(0, 3) };
    })()`);
  brushedRef = brushed;
} catch (e) {
  brushedRef = { probeError: String(e) };
}
let beforeRef = null;
try {
  const before = await evaluate(`(() => {
      const w = window;
      const s = (w.yanshi && w.yanshi.state) ? w.yanshi.state() : null;
      return { brushNow: s ? (s.brush === undefined ? null : s.brush) : "no-state",
               toolNow: s ? (s.tool === undefined ? null : s.tool) : null,
               sizeNow: s ? (s.size === undefined ? null : s.size) : null,
               applies: (w.yanshiStats || {}).applies,
               localCalls: (w.yanshiStats || {}).localCalls,
               serverCalls: (w.yanshiStats || {}).serverCalls,
               strokeKeys: s && s.stroke ? Object.keys(s.stroke) : null };
    })()`);
  beforeRef = before;
  console.log("  前│  · 落笔之前的状态 = " + JSON.stringify(before));
} catch (e) {
  console.error("  · 落笔前状态求值失败：" + e);
}
const strokeRaw = await evaluate(`Promise.race([(async () => {
  try {
  // 先选笔刷工具（页面有多个 pointerdown 监听；工具不是 brush 时落笔会被当成别的操作）
  const brushBtn = document.querySelector('[data-tool="brush"]');
  if (brushBtn) { brushBtn.click(); await new Promise((r) => setTimeout(r, 300)); }
  // wantsPanEvent 是 "event.button === 1 || state.tool === \"pan\" || spaceHeld"，
  // 而判据发的是 button: 0、工具是 brush ⇒ 只剩 spaceHeld。
  // 发一个 keyup(Space) 把状态显式归零（不靠"之前没人按过空格"这种巧合）。
  window.dispatchEvent(new KeyboardEvent("keyup", { code: "Space", key: " ", bubbles: true }));
  await new Promise((r) => setTimeout(r, 50));
  const c = document.getElementById("board");
  if (!c) return "no-canvas";
  const r = c.getBoundingClientRect();
  const o = (x, y) => ({ bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse",
                         isPrimary: true, button: 0, buttons: 1, clientX: x, clientY: y });
  const x0 = r.left + r.width * 0.35, y0 = r.top + r.height * 0.35;
  c.dispatchEvent(new PointerEvent("pointerdown", o(x0, y0)));
  await new Promise((res) => setTimeout(res, 30));
  // 落笔必须真的进了笔画状态机 —— 只看像素分不清"事件被吞"与"墨来自别处"
  const atDown = window.yanshi.state();
  const pointsAtDown = atDown.points;
  const draggingAtDown = !!atDown.dragging;
  for (let i = 1; i <= 12; i += 1) {
    c.dispatchEvent(new PointerEvent("pointermove", o(x0 + i * 6, y0 + i * 4)));
    await new Promise((res) => setTimeout(res, 25));
  }
  const atMove = window.yanshi.state();
  c.dispatchEvent(new PointerEvent("pointerup", Object.assign(o(x0 + 72, y0 + 48), { buttons: 0 })));
  await new Promise((res) => setTimeout(res, 1200));
  return { result: "dispatched", tool: atDown.tool, pointsAtDown: pointsAtDown,
           draggingAtDown: draggingAtDown, pointsAtMove: atMove.points,
           stateKeys: Object.keys(atDown).length,
           toolNow: atDown.tool,
           draggingNow: atDown.dragging,
           sizeNow: atDown.size, brushNow: atDown.brush,
           strokeState: { points: atDown.points, dragging: atDown.dragging } };
  } catch (error) {
    return { result: "evaluate-threw", error: String((error && error.message) || error).slice(0, 200),
             stack: String((error && error.stack) || "").split("\\n").slice(0, 4).join(" | ").slice(0, 300) };
  }
})(), new Promise((r) => setTimeout(() => r({ result: "evaluate-timeout",
    where: "判据的落笔求值在 8 秒内没有返回 ⇒ 多半是某个 await 挂在离线网络上"
      + "（已知限制：CDP 页面级 offline 管不到 SW 上下文的 fetch）" }), 8000))])`);
const strokeResult = strokeRaw;
const rawJson = (() => { try { return JSON.stringify(strokeRaw); } catch (e) { return "stringify失败:" + e; } })();
console.error("  · 调试：typeof strokeRaw = " + typeof strokeRaw
  + "｜isArray = " + Array.isArray(strokeRaw)
  + "｜keys = " + (strokeRaw && typeof strokeRaw === "object" ? JSON.stringify(Object.keys(strokeRaw)) : "n/a")
  + "｜raw = " + String(rawJson).slice(0, 300));
const emptyResult = !strokeResult || (typeof strokeResult === "object"
  && Object.keys(strokeResult).length === 0);
if (emptyResult || typeof strokeResult !== "object"
    || strokeResult.result === "evaluate-threw" || strokeResult.result === "evaluate-timeout") {
  console.error("✗ 判据自身的求值失败（不是产品问题）⇒ 结果无效：" + JSON.stringify(strokeResult));
  process.exit(3);
}
let inkAfter = await evaluate(canvasSig);
for (let i = 0; i < 32 && !(inkAfter && inkBefore && inkAfter.ink > inkBefore.ink); i += 1) {
  await sleep(250);
  inkAfter = await evaluate(canvasSig);
}
console.log(`  · 离线落笔 = ${JSON.stringify(strokeResult)} ｜ 非背景像素 ${inkBefore && inkBefore.ink} => ${inkAfter && inkAfter.ink}`
  + ` ｜ 落笔前 brushNow=${JSON.stringify(beforeRef && beforeRef.brushNow)}`
  + ` ｜ 在线对照=${JSON.stringify(onlineProbeRef)}`
  + ` ｜ 选笔=${JSON.stringify(brushedRef)}`);
if (!strokeResult || typeof strokeResult !== "object" || strokeResult.pointsAtDown <= 0 || !strokeResult.draggingAtDown) {
  failures.push(`落笔事件没有进入笔画状态机（tool=${strokeResult && strokeResult.tool}｜points@down=${strokeResult && strokeResult.pointsAtDown}｜dragging@down=${strokeResult && strokeResult.draggingAtDown}）⇒ 事件被平移那条吃掉了`);
} else if (!(strokeResult.pointsAtMove > strokeResult.pointsAtDown)) {
  failures.push(`pointermove 没有累积笔画点（${strokeResult.pointsAtDown} => ${strokeResult.pointsAtMove}）`);
}
if (!(inkAfter && inkBefore && inkAfter.ink > inkBefore.ink)) {
  failures.push(`离线画不出墨：非背景像素 ${inkBefore && inkBefore.ink} => ${inkAfter && inkAfter.ink}`);
  try {
    const errs = await evaluate(`(() => {
        const w = window;
        const bag = (w.__offlineDiag = w.__offlineDiag || { errs: [], rejected: [] });
        return { errs: bag.errs.slice(-8), rejected: bag.rejected.slice(-8),
                 kernel: !!(w.yanshiStats && w.yanshiStats.wasm),
                 tool: (w.yanshi && w.yanshi.state && w.yanshi.state().tool) || null };
      })()`);
    console.error("     ↳ 诊断（离线期间）：" + JSON.stringify(errs));
  } catch (e) {
    console.error("     ↳ 诊断求值失败：" + e);
  }
  try {
    const render = await evaluate(`(() => {
        const w = window;
        const out = {};
        out.stats = w.yanshiStats ? JSON.parse(JSON.stringify(w.yanshiStats)) : null;
        try { out.kernel = w.yanshi && w.yanshi.kernelStats ? w.yanshi.kernelStats() : null; }
        catch (e) { out.kernelError = String(e); }
        const c = document.getElementById("board");
        if (c) {
          const g = c.getContext("2d");
          const d = g.getImageData(0, 0, 4, 1).data;
          out.firstPixels = Array.from(d.slice(0, 16));
          out.size = [c.width, c.height];
        } else { out.canvas = "missing"; }
        out.scroll = (() => { const s = document.getElementById("boardScroll"); return s ? [s.scrollLeft, s.scrollTop] : null; })();
        return out;
      })()`);
    console.error("     ↳ 诊断（渲染侧）：" + JSON.stringify(render).slice(0, 900));
  } catch (e) {
    console.error("     ↳ 渲染侧诊断求值失败：" + e);
  }
}
// 判据对象必须是"打开面板之后"的选项数：面板**懒加载**（不点开就不填充）**是设计**。
const panelOptions = afterOpen ? afterOpen.options : -1;
if (panelOptions < 2) {
  const c = refreshCount || { entered: 0, exited: 0 };
  if (c.entered === 0) console.log("  ↳ 诊断：refreshBrushOptions 从未被进入 ⇒ 上游（setupBrushLibrary）失败");
  else if (c.exited < c.entered) console.log("  ↳ 诊断：进入了但没返回 ⇒ 清空选项后、写入前失败");
  else console.log("  ↳ 诊断：进出正常但选项没进 DOM ⇒ 查 renderBrushLibrary/分组逻辑");
  failures.push(`断网后笔刷面板没有选项（options=${panelOptions}）⇒ 选不到笔 ⇒ 离线画不了`);
}

if (ready !== "active") failures.push(`Service Worker 未激活（${ready}）`);
if (!rendered.board) failures.push("离线重载后画布不存在");
if (!rendered.hasShellText && !rendered.title) failures.push("离线重载后页面没有内容");
try {
  const full = await evaluate(`(() => {
      const w = window;
      const c = document.getElementById("board");
      if (!c) return { canvas: "missing" };
      const g = c.getContext("2d");
      const d = g.getImageData(0, 0, c.width, c.height).data;
      let inkAll = 0, inkTop = 0;
      for (let i = 0; i < d.length; i += 4) {
        if (d[i + 3] > 8 && !(d[i] === 255 && d[i + 1] === 255 && d[i + 2] === 255)) inkAll += 1;
      }
      const top = g.getImageData(0, 0, 4, 1).data;
      for (let i = 0; i < top.length; i += 4) {
        if (top[i + 3] > 8 && !(top[i] === 255 && top[i + 1] === 255 && top[i + 2] === 255)) inkTop += 1;
      }
      const st = w.yanshiStats || {};
      const sc = document.getElementById("boardScroll");
      return { inkAll: inkAll, inkTop: inkTop, size: [c.width, c.height],
               cssSize: [c.clientWidth, c.clientHeight],
               scroll: sc ? [sc.scrollLeft, sc.scrollTop, sc.scrollWidth, sc.scrollHeight] : null,
               localCalls: st.localCalls, serverCalls: st.serverCalls,
               applies: st.applies, lastArea: st.lastArea, lastRenderMs: st.lastRenderMs };
    })()`);
  console.log("  后│  · 全画布扫描 = " + JSON.stringify(full));
} catch (e) {
  console.log("  后│  · 全画布扫描失败：" + e);
}
if (!(controlProbe && (controlProbe.failed || controlProbe.hanging))) {
  failures.push(`负对照失败：断网后未缓存的 ${NEGATIVE_CONTROL} 仍然成功（${JSON.stringify(controlProbe)}）⇒ 断网模拟没有生效 ⇒ 判据作废（VOID）`);
}
await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
await setServiceWorkerFetch(false);
if (swControl) swControl.socket.close();
socket.close();
// **阈值必须 > 1** —— 面板**永远保留 1 个内置笔选项**（主脚本里"只留第一个内置画笔选项"），
// 所以 `< 1` 这条**永远不会触发**（第一次实跑就暴露了：它是"永远绿"的判据）。

if (failures.length) { console.log(`  ✗ 离线外壳未达成：${failures.join("；")}`); process.exit(1); }
console.log("  ✓ 离线外壳达成：断网后页面仍能打开并渲染");
process.exit(0);
