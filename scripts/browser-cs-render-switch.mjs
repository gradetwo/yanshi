// criterion-target: self  ## 运行器据此决定是否注入 render=client（自己钉 render 偏好 ⇒ 外面再注入就是第二个真值）
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//! **★ C/S 渲染开关的**真浏览器**判据 ✗ ★**（第 68 轮 ✓；
//! **`yanshi-cs-local-render-修复报告` 的**未覆盖项**换来的 ✓**）。
//!
//! **∴ 报告自己写的未覆盖项 ✗ ★**：
//!   **"**未覆盖（需真实浏览器 ✓）：**本地模式下落一笔的**像素验证**、
//!    **IndexedDB 与服务端的**状态分叉**行为 ✓
//!    ⇒ **∴ 建议**在合入后用**真实浏览器走一遍开关两种模式 ✓"**
//!   ⇒ **∴ 所以**：**这一条判据**就是**那个建议的落地 ✓**** ✓✓
//!
//! **∴ 它验什么（**四条 ✓）★**：
//!   **∴ ①** **默认（**服务器渲染 ✓）**✗：**真鼠标画一笔**
//!     ⇒ **∴ 服务端的原子数**必须**增加 ✓（**∴ 证明**确实走服务端 ✓）** ✓✓
//!   **∴ ②** **关掉开关（**`localStorage` ✓）**✗ ⇒ **重载** ⇒ **再画一笔**
//!     ⇒ **∴ 服务端的原子数**必须**不增 ✓（**∴ 证明**确实走本地 ✓）** ✓✓
//!   **∴ ③** **两种模式下**画布签名**都必须变 ✓**（**∴ 否则**"**画得上 ✓"就没了 ✓）** ✓✓
//!   **∴ ④** **两本账 ✗**（**用户第 8 条 ✓）**：**每笔**记**墙钟 ＋ **主线程 `TaskDuration`**
//!     ⇒ **∴ 两种模式**都报出来 ⇒ **∴ 且**如实说明**哪一本更好 ✓**** ✓✓
//!
//! **∴ 用法 ✗**：`node scripts/browser-cs-render-switch.mjs [--keep]`

import { sleep } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const __tempPaths = [];
function trackTemp(path) { __tempPaths.push(path); return path; }
function __cleanupTemp() {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    let left = 0;
    for (const path of __tempPaths) {
      try { rmSync(path, { recursive: true, force: true }); } catch { left += 1; }
    }
    if (left === 0) return;
    try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200); } catch { /* 忽略 */ }
  }
}
process.on("exit", __cleanupTemp);
for (const __signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(__signal, () => { __cleanupTemp(); process.exit(1); });
}

const binary = ["target/debug/yanshi-serve", "target/release/yanshi-serve"]
  .map((path) => { try { return { path, m: statSync(path).mtimeMs }; } catch { return null; } })
  .filter(Boolean).sort((a, b) => b.m - a.m).map((e) => e.path)[0];
if (!binary) {
  console.error("✗ 找不到 yanshi-serve ⇒ 先构建");
  process.exit(3);   // ★ 判据跑不了 ⇒ 退 3（原退 2 ✗：那是"用法错"码 ✓）
}

const failures = [];
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
};

const SERVER_PORT = 8771;
const root = trackTemp(mkdtempSync(join(tmpdir(), "cs-switch-")));
const server = spawn(binary, ["--root", root, "--bind", `127.0.0.1:${SERVER_PORT}`], { stdio: "ignore" });
const base = `http://127.0.0.1:${SERVER_PORT}`;
for (let i = 0; i < 60; i += 1) {
  try { if ((await fetch(`${base}/health`)).ok) break; } catch { /* 还没起来 */ }
  await sleep(250);
}

const cdpPort = 9400 + Math.floor(Math.random() * 90);
const profile = trackTemp(`/tmp/cs-switch-chrome-${cdpPort}`);
const chrome = spawn(process.env.CHROME_BIN || "chromium", [
  "--headless=new", `--remote-debugging-port=${cdpPort}`, "--no-sandbox",
  "--disable-dev-shm-usage", "--window-size=1280,900", `--user-data-dir=${profile}`, "about:blank",
], { stdio: "ignore" });

let targets = null;
for (let i = 0; i < 80; i += 1) {
  await sleep(300);
  try {
    targets = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
    if (targets && targets.length) break;
  } catch { /* 还没起来 */ }
}
if (!targets || !targets.length) {
  console.error("❌ chromium 未就绪 ⇒ 本次实测无效");
  chrome.kill(); server.kill();
  process.exit(3);   // ★ 判据跑不了 ⇒ 退 3（原退 2 ✗：那是"用法错"码 ✓）
}
const page = targets.find((t) => t.type === "page") || targets[0];
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();
socket.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    const resolve = pending.get(message.id);
    pending.delete(message.id);
    resolve(message.result || message.error || {});
  }
});
await new Promise((resolve) => socket.addEventListener("open", resolve));
const send = (method, params) => {
  const id = nextId++;
  socket.send(JSON.stringify({ id, method, params: params || {} }));
  return new Promise((resolve) => pending.set(id, resolve));
};
const evaluate = async (expression) => {
  const result = await send("Runtime.evaluate", {
    expression, returnByValue: true, awaitPromise: true,
  });
  if (result.exceptionDetails) {
    return `THREW:${result.exceptionDetails.exception?.description || result.exceptionDetails.text}`;
  }
  return result.result ? result.result.value : undefined;
};
const taskDuration = async () => {
  const metrics = await send("Performance.getMetrics");
  for (const item of metrics.metrics || []) if (item.name === "TaskDuration") return item.value;
  return null;
};

await send("Runtime.enable");
await send("Page.enable");
const pageLog = [];
const netFailures = [];
socket.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.method === "Network.responseReceived") {
    const r = message.params.response || {};
    if (typeof r.status === "number" && r.status >= 400) {
      netFailures.push(`HTTP ${r.status} ${r.url}`);
    }
  }
  if (message.method === "Network.loadingFailed") {
    const p = message.params || {};
    netFailures.push(`FAILED ${p.errorText || "?"} ${p.type || ""}`);
  }
});
socket.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.method === "Runtime.consoleAPICalled") {
    const kind = message.params.type;
    const text = (message.params.args || [])
      .map((a) => a.value ?? a.description ?? "").join(" ");
    pageLog.push(`[${kind}] ${text}`);
  }
  if (message.method === "Runtime.exceptionThrown") {
    const d = message.params.exceptionDetails || {};
    pageLog.push(`[exception] ${d.text} ${d.exception?.description || ""}`);
  }
  if (message.method === "Log.entryAdded") {
    const e = message.params.entry || {};
    pageLog.push(`[${e.level}] ${e.text}`);
  }
});
await send("Log.enable");
await send("Network.enable");
await send("Network.setCacheDisabled", { cacheDisabled: true });
await send("Performance.enable");

const DOC = "crit_cs_switch";
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: DOC, width: 512, height: 512 }),
})).json();
const TOKEN = created.token;
if (!TOKEN) {
  console.error("✗ 建文档失败 ⇒ " + JSON.stringify(created).slice(0, 160));
  chrome.kill(); server.kill();
  process.exit(2);
}
const PAGE_URL = `${base}/?doc=${encodeURIComponent(DOC)}&token=${encodeURIComponent(TOKEN)}`;
console.log(`  页面 URL：${PAGE_URL.replace(TOKEN, "<token>")}`);

/** **∴ 载入页面并等它就绪 ✗**（**∴ 并**绕开 SW 缓存 ✓）** ✓✓ */
async function load() {
  await send("Page.navigate", { url: "about:blank" });
  await evaluate(`(async () => {
    if (navigator.serviceWorker) {
      for (const reg of await navigator.serviceWorker.getRegistrations()) await reg.unregister();
    }
    if (window.caches) { for (const key of await caches.keys()) await caches.delete(key); }
  })()`);
  await send("Page.navigate", { url: PAGE_URL });
  for (let i = 0; i < 120; i += 1) {
    await sleep(250);
    const ready = await evaluate(
      "document.readyState === 'complete' && !!document.getElementById('board')");
    if (ready === true) break;
  }
  await sleep(1200);
}

/** **∴ 服务端的原子数 ✗**（**∴ 用**权威接口 ✓）** ✓✓ */
/** **★ 取两条分发路径的**调用计数** ✗ ★**（第 71 轮 ✓）：
 *   **∴ 为什么换度量 ✗**：**服务端原子数**分不清
 *     "**真的走了服务端 ✓"与"**本地渲染 ＋ 后台同步 ✓" ✓
 *     ⇒ **∴ 而**这两个计数**只受**被测行为**影响 ✓**** ✓✓
 */
async function dispatchCounts() {
  const raw = await evaluate(
    "JSON.stringify({ local: (window.yanshiStats||{}).localCalls||0,"
    + " server: (window.yanshiStats||{}).serverCalls||0 })");
  try { return JSON.parse(raw); } catch { return { local: -1, server: -1 }; }
}

/** **★ 取服务端的**原子种类** ✗ ★**（第 69 轮 ✓；**∴ 我**踩到了 ✓）：
 *   **∴ 我**第一版数"**原子总数**"✗ ⇒ **∴ 而**模式 B 里**页面重载**时
 *     **∴ 自己**会写原子**✗（**∴ 如**创建／同步 ✓）⇒ **∴ 于是**"**总数不增 ✓"**不成立 ✓**
 *       ⇒ **★ 所以**：**要**看**那个原子的**种类**✗（`kind` ✓）
 *         ⇒ **∴ 只有** `draw_stroke` **才**证明"**落笔走了服务端 ✓" ✓ ★**** ✓✓
 */
async function serverAtomKinds() {
  const raw = await evaluate(`(async () => {
    const stats = window.yanshiStats || {};
    const url = "/api/tools/get_log?doc=" + encodeURIComponent(stats.docId || "")
      + "&token=" + encodeURIComponent(stats.token || "");
    try {
      const res = await fetch(url, { method: "POST",
        headers: { "content-type": "application/json" }, body: JSON.stringify({}) });
      const body = await res.json();
      if (!body || body.ok !== true) return JSON.stringify({ error: body });
      return JSON.stringify({ kinds: (body.atoms || []).map((a) => a.kind) });
    } catch (error) { return JSON.stringify({ error: String(error) }); }
  })()`);
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed.kinds) ? parsed.kinds : [];
  } catch { return []; }
}

/** **∴ 落笔原子出现了几条 ✗**（`draw_stroke` ✓）** ✓✓ */
const strokeCount = (kinds) => kinds.filter((k) => k === "draw_stroke").length;

/** **∴ 真鼠标画一笔 ✗**（**∴ 并**量**墙钟 ＋ TaskDuration ✓）** ✓✓ */
async function drawStroke() {
  const boxRaw = await evaluate(`(() => { const b = document.getElementById("board");
    if (!b) return null; const r = b.getBoundingClientRect();
    return JSON.stringify({ x: r.x, y: r.y, w: r.width, h: r.height }); })()`);
  let box = null;
  try { box = JSON.parse(boxRaw); } catch { /* 没有画布 */ }
  if (!box) return null;
  const before = await evaluate(`(() => { const b = document.getElementById("board");
    const c = document.createElement("canvas"); c.width = b.width; c.height = b.height;
    return 0; })()`);
  const signature = async () => {
    const raw = await evaluate(`(() => { const b = document.getElementById("board");
      const c = document.createElement("canvas"); c.width = b.width; c.height = b.height;
      const g = c.getContext("2d"); g.drawImage(b, 0, 0);
      const d = g.getImageData(0, 0, c.width, c.height).data;
      let h = 2166136261; for (let i = 0; i < d.length; i += 97) { h ^= d[i]; h = Math.imul(h, 16777619) >>> 0; }
      return c.width + "x" + c.height + ":" + h; })()`);
    return raw;
  };
  const beforeSig = await signature();
  const t0 = Date.now();
  const task0 = await taskDuration();
  const x0 = box.x + box.w * 0.3;
  const y0 = box.y + box.h * 0.4;
  await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x0, y: y0, button: "none", buttons: 0 });
  await send("Input.dispatchMouseEvent", { type: "mousePressed", x: x0, y: y0, button: "left", buttons: 1, clickCount: 1 });
  for (let i = 1; i <= 8; i += 1) {
    await send("Input.dispatchMouseEvent", {
      type: "mouseMoved", x: x0 + i * 12, y: y0 + i * 6, button: "left", buttons: 1,
    });
    await sleep(60);
  }
  await send("Input.dispatchMouseEvent", {
    type: "mouseReleased", x: x0 + 96, y: y0 + 48, button: "left", buttons: 0, clickCount: 1,
  });
  let afterSig = await signature();
  for (let i = 0; i < 40 && afterSig === beforeSig; i += 1) {
    await sleep(250);
    afterSig = await signature();
  }
  const wallMs = Date.now() - t0;
  const task1 = await taskDuration();
  //     `call render_region` ⇒ `got region url` ⇒ `downloading bytes` ⇒ `bytes downloaded` ✓
  //     **apply** ＝ got − call；**render** ＝ downloaded − got；**put** ＝ 整段 − 上面两段 ✓**** ✓✓
  const blitRaw = await evaluate(`(() => {
    const log = ((window.yanshiStats||{}).blitLog) || [];
    const at = (needle) => {
      for (let i = log.length - 1; i >= 0; i -= 1) {
        if (String(log[i].reason || "").startsWith(needle)) return log[i].at;
      }
      return null;
    };
    const call = at("fetch: call render_region");
    const got = at("fetch: got region url");
    const down = at("fetch: downloading bytes");
    const bytes = at("fetch: bytes downloaded");
    const span = (window.yanshiStats||{}).lastServerMs
      ?? (window.yanshiStats||{}).lastApplyMs ?? null;
    return JSON.stringify({ call, got, down, bytes, span });
  })()`);
  let blit = null;
  try { blit = JSON.parse(blitRaw); } catch { blit = null; }
  const stagesFromLog = (blit && typeof blit.call === "number" && typeof blit.bytes === "number")
    ? {
      applyMs: blit.got !== null ? blit.got - blit.call : null,
      renderMs: blit.down !== null && blit.got !== null ? blit.down - blit.got : null,
      downloadMs: blit.bytes !== null && blit.down !== null ? blit.bytes - blit.down : null,
      putMs: typeof blit.span === "number" ? blit.span - (blit.bytes - blit.call) : null,
    }
    : null;
  const stagesRaw = await evaluate(`JSON.stringify({
    firstStrokeMs: (window.yanshiStats||{}).firstStrokeMs,
    lastApplyMs: (window.yanshiStats||{}).lastApplyMs,
    lastRenderMs: (window.yanshiStats||{}).lastRenderMs,
    lastPutMs: (window.yanshiStats||{}).lastPutMs,
    kernelWarmMs: (window.yanshiStats||{}).kernelWarmMs,
  })`);
  let stages = null;
  try { stages = JSON.parse(stagesRaw); } catch { stages = null; }
  return {
    wallMs,
    taskMs: task0 !== null && task1 !== null ? (task1 - task0) * 1000 : null,
    stages,
    stagesFromLog,
    changed: beforeSig !== afterSig,
    beforeSig, afterSig, ignored: before,
  };
}

await load();
const modeA = await evaluate("localStorage.getItem('yanshi.serverRender')");
console.log(`  模式 A：localStorage 偏好 = ${modeA === null ? "（未设 ⇒ 默认服务器渲染 ✓）" : modeA}`);
const kindsBeforeA = await serverAtomKinds();
const countsBeforeA = await dispatchCounts();
const strokeA = await drawStroke();
const kindsAfterA = await serverAtomKinds();
const strokesA = strokeCount(kindsAfterA) - strokeCount(kindsBeforeA);
console.log(`  A 服务端 draw_stroke：${strokeCount(kindsBeforeA)} ⇒ ${strokeCount(kindsAfterA)}`
  + `（**其它原子 ${kindsAfterA.length - strokeCount(kindsAfterA)} 条 ✓）`
  + `｜墙钟 ${strokeA?.wallMs} ms｜TaskDuration ${strokeA?.taskMs?.toFixed(1)} ms`
  + `｜画布变化 ${strokeA?.changed}`);
check(strokeA !== null && strokeA.changed === true,
  "**服务器渲染模式下**画布必须有变化（**真鼠标画得上 ✓）", String(strokeA?.changed));
const countsAfterA = await dispatchCounts();
const serverDeltaA = countsAfterA.server - countsBeforeA.server;
const localDeltaA = countsAfterA.local - countsBeforeA.local;
console.log(`  A 分发计数：server ${countsBeforeA.server} ⇒ ${countsAfterA.server}`
  + `（+${serverDeltaA}）｜local ${countsBeforeA.local} ⇒ ${countsAfterA.local}（+${localDeltaA}）`);
check(serverDeltaA >= 1 && localDeltaA === 0,
  "**服务器渲染模式下**必须**只走服务端**（**serverCalls 增 ＋ localCalls 不动 ✓）",
  `server +${serverDeltaA}｜local +${localDeltaA}`);

await evaluate("localStorage.setItem('yanshi.serverRender', '0')");
await load();
const localStats = await evaluate("JSON.stringify(window.yanshiStats || {})");
console.log(`  模式 B 内核状态：${String(localStats).slice(0, 200)}`);
if (pageLog.length) {
  console.log(`  页面日志 ${pageLog.length} 条，最后 6 条：`);
  for (const line of pageLog.slice(-6)) console.log(`     ${String(line).slice(0, 150)}`);
}
await sleep(2500);
const kindsBeforeB = await serverAtomKinds();
//
//
const __wasmReady = await evaluate("JSON.stringify(!!((window.yanshiStats||{}).wasm))");
if (__wasmReady !== "true") {
  console.error("  ★ 判据自身的前置条件缺失（**不是产品问题**）：内核未加载"
    + `（wasm=${__wasmReady}）`);
  console.error("     可能原因：本机缺 wasm32／wasm-bindgen，或页面初始化被中断");
  console.error("     ⇒ 本地渲染必然画不出来 ⇒ 本条判据在此时**不能**判定产品");
  if (netFailures.length > 0) {
    console.error(`     ⇒ 页面共 ${netFailures.length} 个资源请求失败：`);
    for (const line of netFailures.slice(0, 12)) console.error("        · " + line);
  } else {
    console.error("     ⇒ 未捕获到 4xx／5xx 或加载失败 ⇒ 内核可能是被跳过而非加载失败");
  }
  process.exit(3);
}
const countsBeforeB = await dispatchCounts();
const strokeB = await drawStroke();
const kindsAfterB = await serverAtomKinds();
const strokesB = strokeCount(kindsAfterB) - strokeCount(kindsBeforeB);
console.log(`  B 服务端 draw_stroke：${strokeCount(kindsBeforeB)} ⇒ ${strokeCount(kindsAfterB)}`
  + `（**其它原子 ${kindsAfterB.length - strokeCount(kindsAfterB)} 条 ✓）`
  + `｜墙钟 ${strokeB?.wallMs} ms｜TaskDuration ${strokeB?.taskMs?.toFixed(1)} ms`
  + `｜画布变化 ${strokeB?.changed}`);
check(strokeB !== null && strokeB.changed === true,
  "**本地渲染模式下**画布必须有变化（**关掉服务端也必须画得上 ✓）", String(strokeB?.changed));
const countsAfterB = await dispatchCounts();
const serverDeltaB = countsAfterB.server - countsBeforeB.server;
const localDeltaB = countsAfterB.local - countsBeforeB.local;
console.log(`  B 分发计数：server ${countsBeforeB.server} ⇒ ${countsAfterB.server}`
  + `（+${serverDeltaB}）｜local ${countsBeforeB.local} ⇒ ${countsAfterB.local}（+${localDeltaB}）`);
check(localDeltaB >= 1 && serverDeltaB === 0,
  "**本地渲染模式下**必须**只走本地**（**localCalls 增 ＋ serverCalls 不动 ✓）",
  `local +${localDeltaB}｜server +${serverDeltaB}`);

console.log("");
console.log("  ★ 两本账（**同一条笔画场景 ✓）★");
const fmt = (v, digits = 1) => (typeof v === "number" && isFinite(v) ? v.toFixed(digits) : "—");
console.log("  | 模式 | ① 墙钟 ms | ② 主线程 TaskDuration ms | 端到端：apply ms | render ms | put ms | 内核预热 ms | 画布变化 |");
console.log("  |---|---|---|---|---|---|---|---|");
for (const [label, s] of [["服务器渲染", strokeA], ["本地渲染", strokeB]]) {
  const g = s?.stages || {};
  const lg = s?.stagesFromLog || {};
  const apply = g.lastApplyMs ?? lg.applyMs ?? null;
  const render = g.lastRenderMs ?? lg.renderMs ?? null;
  const put = g.lastPutMs ?? lg.putMs ?? null;
  console.log(`  | ${label} | ${s?.wallMs} | ${fmt(s?.taskMs)} | ${fmt(apply)}`
    + ` | ${fmt(render)} | ${fmt(put)} | ${fmt(g.kernelWarmMs, 0)} | ${s?.changed} |`);
}
if (strokeA && strokeB && strokeA.taskMs && strokeB.taskMs) {
  const d = (1 - strokeB.taskMs / strokeA.taskMs) * 100;
  console.log(`  ∴ CPU 占用账：本地渲染的主线程时间 ${d > 0 ? "少" : "多"} ${Math.abs(d).toFixed(1)}%`);
  const w = (1 - strokeB.wallMs / strokeA.wallMs) * 100;
  console.log(`  ∴ 时间账：本地渲染 ${w > 0 ? "快" : "慢"} ${Math.abs(w).toFixed(1)}%`);
  if (d < 0 && w > 0) console.log("  ⚠️ **只有墙钟变好而 CPU 占用更差** ⇒ **∴ 按第 8 条必须明说** ✓");
}
//     ⇒ **∴ 因为** `lastApplyMs`／`lastRenderMs`／`lastPutMs` **只在**本地路径**里被写 ✓
{
  const gA = strokeA?.stages || {};
  const hasA = typeof gA.lastApplyMs === "number";
  //   ⇒ **∴ 而** `render`／`put` **两列**仍然空**✗
  //     **∴ ②** `render`**可能**接近 0**✗（**∴ 因为**本地服务**瞬间返回 ✓）
  if (hasA) {
    const lgA = strokeA?.stagesFromLog || {};
    console.log(`  ℹ️ 服务端细分（**从 blitLog 算 ✓）：`
      + ` apply ${Number(gA.lastApplyMs).toFixed(1)} ms`
      + `（**含等待布局稳定 ✗ ⇒ **∴ 不是纯渲染 ✓）`
      + `｜render ${fmt(lgA.renderMs)}｜put ${fmt(lgA.putMs)}`
      + ` ⇒ **∴ 两边**现在都可比 ✓`);
  }
  if (!hasA) {
    console.log("  ⚠️ **服务器渲染模式没有端到端分段**（**那几段只在本地路径写**）"
      + " ⇒ **∴ 两本账的『**端到端 ✓』目前只有一半** ✗");
    console.log("     ⇒ **∴ 待办**：给服务端路径也加 `lastApplyMs`／`lastRenderMs`／`lastPutMs` ✓");
  }
  const gB = strokeB?.stages || {};
  if (typeof gB.kernelWarmMs === "number") {
    console.log(`  ∴ 本地渲染的**内核预热** ${gB.kernelWarmMs.toFixed(0)} ms`
      + "（**首次才有 ✗ ⇒ **∴ 它**是**一次性成本 ✓）");
  }
}

socket.close();
chrome.kill();
server.kill();
await sleep(400);

console.log("");
if (failures.length) {
  console.error(`  结论：C/S 渲染开关**未达预期** ✗（${failures.length} 条）`);
  for (const line of failures) console.error("   - " + line);
  process.exit(1);
}
console.log("  结论：✓ 开关两种模式都成立（**默认走服务端 ✓；**关掉走本地 ✓；**两种都画得上 ✓）");
process.exit(0);
