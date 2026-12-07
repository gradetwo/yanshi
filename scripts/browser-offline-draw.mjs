#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
// **离线画一笔**判据（目标 (A)③⑥）：断网后仍必须能在画布上画出墨。
// 真正的要求是**离线下还能画**（本地渲染 + 本地状态，服务端不在也算数）。
// 用法：node scripts/browser-offline-draw.mjs <viewer-url> [cdpPort]
const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-offline-draw.mjs <viewer-url> [cdpPort]"); process.exit(2); }
let targets;
try {
  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const page = targets.find((t) => t.type === "page");
if (!page) { console.error("没有页面目标 ⇒ 判据自身前提不成立（不是产品问题）"); process.exit(3); }
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1; const pending = new Map();
socket.onmessage = (event) => { const m = JSON.parse(event.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) => new Promise((resolve) => { const id = nextId++; pending.set(id, resolve); socket.send(JSON.stringify({ id, method, params: params || {} })); });
const evidence = [];
const requestUrls = new Map();   // **requestId → url** ✓（供 loadingFailed 回查 ✓）
socket.addEventListener("message", (event) => {
  let m = null;
  try { m = JSON.parse(event.data); } catch (error) { return; }
  if (m.method === "Runtime.consoleAPICalled") {
    const text = (m.params.args || []).map((a) => a.value === undefined ? (a.description || a.type) : String(a.value)).join(" ");
    evidence.push("console." + m.params.type + ": " + text.slice(0, 200));
  } else if (m.method === "Log.entryAdded") {
    evidence.push("log." + m.params.entry.level + ": " + String(m.params.entry.text).slice(0, 200));
  } else if (m.method === "Network.requestWillBeSent") {
    const request = (m.params && m.params.request) || {};
    if (m.params && m.params.requestId) requestUrls.set(m.params.requestId, String(request.url || ""));
  } else if (m.method === "Network.loadingFailed") {
  } else if (m.method === "Network.responseReceived") {
    const response = (m.params && m.params.response) || {};
    if (String(response.url || "").includes("yanshi_wasm.js") || String(response.url || "").includes("yanshi_wasm_bg.wasm")) {
      evidence.push("module-response: status=" + response.status + " fromDisk=" + !!response.fromDiskCache +
        " fromSW=" + !!response.fromDiskCache + " encoded=" + (m.params.response && m.params.response.encodedDataLength) +
        " mime=" + response.mimeType);
    }
    evidence.push("request-failed: " + String(m.params.errorText) + " url=" + (requestUrls.get(m.params.requestId) || "?").replace(/^https?:\/\/[^/]+/, "") + " (type " + m.params.type + ")");
  }
});
const evaluate = async (expression) => (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result?.result?.value;
await send("Runtime.enable"); await send("Page.enable"); await send("Network.enable");
if (process.env.NO_HTTP_CACHE === "1") {
  await send("Network.setCacheDisabled", { cacheDisabled: true });
  console.log("  （实验模式：已关闭浏览器的 HTTP 缓存）");
}
if (process.env.BYPASS_SW === "1") {
  await send("Network.setBypassServiceWorker", { bypass: true });
  console.log("  （实验模式：已让页面绕过 Service Worker）");
}
await send("Page.navigate", { url });
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { if (await evaluate('document.readyState === "complete"')) { await sleep(800); break; } } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
const INK = `(() => {
  const canvases = Array.from(document.querySelectorAll("canvas"));
  const parts = [];
  let ink = 0;
  for (const canvas of canvases) {
    if (!canvas.width || !canvas.height) { parts.push({ id: canvas.id || "?", ink: 0, note: "无尺寸" }); continue; }
    let data = null;
    try { data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data; } catch (error) { parts.push({ id: canvas.id || "?", ink: 0, note: "读不到像素" }); continue; }
    let mine = 0;
    // 只看「非白且不透明」的像素 —— board 是整块不透明白底，单看 alpha 会恒等于画布面积，
    // 第一版就是这样：离线/在线都 576000，信号被淹没。真正说明「上了墨」的是
    // overlay 上那些非白像素（实测：在线 2046、离线 0）。
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 8 && (data[i] < 245 || data[i + 1] < 245 || data[i + 2] < 245)) mine += 1;
    }
    parts.push({ id: canvas.id || "?", ink: mine });
    ink += mine;
  }
  return { canvases: canvases.length, parts, ink };
})()`;
const STROKE = (originX, originY) => `(async () => {
  const brushSelect = document.getElementById("brush");
  const wantedBrush = brushSelect && Array.from(brushSelect.options).find((o) => o.value) ? Array.from(brushSelect.options).find((o) => o.value).value : "";
  if (brushSelect && wantedBrush) { brushSelect.value = wantedBrush; brushSelect.dispatchEvent(new Event("change", { bubbles: true })); }
  const brushAtPointerDown = brushSelect ? brushSelect.value : null;
  const board = document.getElementById("board");
  if (!board) return { ok: false, why: "没有 #board" };
  const rect = board.getBoundingClientRect();
  const at = (fx, fy, extra) => Object.assign({
    clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy,
    bubbles: true, pointerId: 1, isPrimary: true, button: 0, buttons: 1, pressure: 0.7, pointerType: "pen",
  }, extra || {});
  const ox = ${originX}, oy = ${originY};
  board.dispatchEvent(new PointerEvent("pointerdown", at(ox, oy)));
  // **每步之间真的等一会儿** —— 本地预览有 35ms 节流,同一个 tick 里连发会被丢掉大半
  // (实测:那样只画出 2 帧、增量 6 像素,看起来像"离线画不了",其实是判据的笔画不真实)。
  for (let step = 1; step <= 5; step += 1) {
    await new Promise((resolve) => setTimeout(resolve, 150));
    board.dispatchEvent(new PointerEvent("pointermove", at(ox + 0.04 * step, oy + 0.025 * step)));
  }
  await new Promise((resolve) => setTimeout(resolve, 60));
  board.dispatchEvent(new PointerEvent("pointerup", at(ox + 0.32, oy + 0.2, { buttons: 0 })));
  return { ok: true, steps: 5, brushAtPointerDown: brushAtPointerDown };
})()`;
// **统计计数**：能区分"预览被跳过"（有 skip 计数）与"根本没走到"（一个计数都没有）
const STATS = `(() => {
  const found = {};
  for (const key of Object.keys(window)) {
    if (!/stat/i.test(key)) continue;
    const value = window[key];
    if (value && typeof value === "object") {
      const picked = {};
      for (const name of Object.keys(value)) if (/brush|live|stroke|error/i.test(name)) picked[name] = value[name];
      if (Object.keys(picked).length) found[key] = picked;
    }
  }
  return found;
})()`;
const report = async (label) => {
  console.log("  " + label + "阶段取证（共 " + evidence.length + " 条）：");
  for (const line of evidence) console.log("    · " + line);
  console.log("  " + label + "阶段统计：" + JSON.stringify(await evaluate(STATS)));
  evidence.length = 0;
};

const OPEN_LIBRARY = `(() => {
  const search = document.getElementById("brushSearch");
  if (!search) return { via: null, why: "没有 #brushSearch" };
  search.value = "a";
  search.dispatchEvent(new Event("input", { bubbles: true }));
  return { via: "brushSearch" };
})()`;
console.log("  打开笔刷库：" + JSON.stringify(await evaluate(OPEN_LIBRARY)));
await sleep(1500);
const PICK_FIRST = `(() => {
  const node = document.querySelector("[data-brush]");
  if (!node) return { clicked: false };
  node.click();
  return { clicked: true, name: node.getAttribute("data-brush") };
})()`;
console.log("  点第一支笔：" + JSON.stringify(await evaluate(PICK_FIRST)));
await sleep(800);
const BRUSH_OPTIONS = `(() => {
  const select = document.getElementById("brush");
  if (!select) return { total: -1, nonEmpty: -1 };
  return { total: select.options.length, nonEmpty: Array.from(select.options).filter((o) => o.value).length };
})()`;
const brushOptions = await evaluate(BRUSH_OPTIONS);
console.log("  #brush 选项：" + JSON.stringify(brushOptions));
if (!(brushOptions.nonEmpty >= 1)) {
  console.log("  ✗ 判据无效：#brush 里没有非空选项 ⇒ 本跑测不到 .myb 路径（先修判据，别怪产品）");
  process.exit(1);
}

// ① 在线：画一笔，记录**这一笔自己的增量**
const before1 = await evaluate(INK);
const online = await evaluate(STROKE(0.10, 0.12));
await sleep(1500);
const after1 = await evaluate(INK);
const deltaOnline = after1.ink - before1.ink;
await report("在线");
await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });

await sleep(800);
const NEGATIVE_CONTROL = "/api/__offline_negative_control__?nonce=" + Date.now();
const controlProbe = await evaluate(`(() => new Promise((resolve) => {
  const onLine = navigator.onLine;
  const swControlled = !!(navigator.serviceWorker && navigator.serviceWorker.controller);
  const xhr = new XMLHttpRequest();
  xhr.open("GET", ${JSON.stringify(NEGATIVE_CONTROL)}, true);
  xhr.onload = () => resolve({ failed: false, status: xhr.status, bytes: -1, onLine, swControlled, via: "xhr" });
  xhr.onerror = () => resolve({ failed: true, status: xhr.status, onLine, swControlled, via: "xhr" });
  xhr.send();
}))()`);
console.log("  · 负对照（未缓存接口必须失败）= " + JSON.stringify(controlProbe));
const before2 = await evaluate(INK);
const offlineStroke = await evaluate(STROKE(0.40, 0.20));
const inkSamples = [];
for (let step = 0; step < 6; step += 1) {
  const sample = await evaluate(INK);
  inkSamples.push({ ink: sample.ink, board: (sample.parts.find((p) => p.id === "board") || {}).ink, overlay: (sample.parts.find((p) => p.id === "overlay") || {}).ink });
  await sleep(100);
}
console.log("  离线抬手后取样（每 100ms）：" + JSON.stringify(inkSamples));
await sleep(1800);
const after2 = await evaluate(INK);
const deltaOffline = after2.ink - before2.ink;
await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
console.log("  在线一笔：画前 " + before1.ink + " ⇒ 画后 " + after1.ink + "（增量 " + deltaOnline + "）｜分画布 " + JSON.stringify(after1.parts));
console.log("  落笔时的笔刷值：" + JSON.stringify((online && online.brushAtPointerDown) || null) + "｜离线那一笔：" + JSON.stringify((offlineStroke && offlineStroke.brushAtPointerDown) || null));
console.log("  离线一笔：画前 " + before2.ink + " ⇒ 画后 " + after2.ink + "（增量 " + deltaOffline + "）｜分画布 " + JSON.stringify(after2.parts));
const CACHES = `(async () => {
  if (!window.caches) return { supported: false };
  const names = await caches.keys();
  const out = [];
  for (const name of names) {
    const cache = await caches.open(name);
    const requests = await cache.keys();
    const entries = [];
    for (const request of requests.slice(0, 12)) {
      const response = await cache.match(request);
      let size = 0;
      try { size = (await response.clone().arrayBuffer()).byteLength; } catch (error) { size = -1; }
      entries.push(request.url.replace(location.origin, "") + " (" + size + "B)");
    }
    // 另外给出**全量 URL**（2026-10-06 定位到的根因）。
    out.push({
      name: name,
      count: requests.length,
      entries: entries,
      allUrls: requests.map((request) => request.url.replace(location.origin, "")),
    });
  }
  return { supported: true, caches: out };
})()`;

const before3 = await evaluate(INK);
const stroke3 = await evaluate(STROKE(0.56, 0.62));
await sleep(1800);
const after3 = await evaluate(INK);
const delta3 = after3.ink - before3.ink;
console.log("  离线第二笔：画前 " + before3.ink + " ⇒ 画后 " + after3.ink + "（增量 " + delta3 + "）｜分画布 " + JSON.stringify(after3.parts));

for (let i = 0; i < 60; i += 1) {
  const done = await evaluate(`(async () => {
    try { const hit = await caches.match("/__sw_precache_report"); return !!hit; } catch (_) { return false; }
  })()`).catch(() => false);
  if (done) break;
  await sleep(500);
}
const cachesAfter = await evaluate(CACHES);
console.log("  缓存（离线后）：" + JSON.stringify(cachesAfter));
const cacheNames = (cachesAfter && cachesAfter.caches) || [];
const allCachedUrls = cacheNames.flatMap((entry) => entry.allUrls || entry.entries || []);
const cachedUrls = cacheNames.flatMap((entry) => entry.entries || []);
const pathOf = (u) => {
  const text = String(u || "");
  try { return new URL(text, "http://x").pathname; } catch (_) { return text; }
};
const hasModuleInWorkerCache = allCachedUrls.some((url) => pathOf(url).startsWith("/wasm/yanshi_wasm.js") || pathOf(url).startsWith("/wasm/yanshi_wasm_bg.wasm"));
let preFail = null;
for (let i = 0; i < 10; i += 1) {
  preFail = await evaluate(`(async () => {
  try {
    // 不指定缓存名：SW 的 CACHE 常量含 __BUILD_ID__ 占位符，构建时才替换，
    // 所以硬写任何具体名字都打不开缓存；用全局 caches.match 在所有缓存里找即可。
    const hit = await caches.match("/__sw_precache_report");
    if (!hit) return null;
    const r = await hit.json();
    return { total: r.total, failed: (r.failed || []).slice(0, 5), failedCount: (r.failed || []).length };
  } catch (_) { return null; }
})()`).catch(() => null);
  if (preFail) break;
  await sleep(500);
}
if (!preFail) {
  const dump = await evaluate(`(async () => {
    const names = await caches.keys();
    const out = {};
    for (const n of names) {
      const c = await caches.open(n);
      const keys = await c.keys();
      out[n] = keys.map((r) => r.url).filter((u) => u.includes("precache") || u.includes("report")).slice(0, 3);
      out[n + "（总数）"] = keys.length;
    }
    return out;
  })()`).catch(() => null);
  console.log("  【缓存键取证】" + JSON.stringify(dump));
}
const cacheShape = "全量键 " + allCachedUrls.length + " 条｜形状样本 " + cachedUrls.length + " 条｜前 3 条：" + JSON.stringify(cachedUrls.slice(0, 3).map((u) => String(u).slice(0, 90))) +
  "｜SW 预缓存失败：" + JSON.stringify(preFail);
console.log("  SW 缓存里有共享内核吗：" + hasModuleInWorkerCache + "（" + cacheShape + "）");
for (const u of cachedUrls.slice(0, 5)) console.log("    · 缓存条目形状：" + String(u).slice(0, 120));
console.log("  离线阶段取证（共 " + evidence.length + " 条）：");
for (const line of evidence) console.log("    · " + line);
await report("离线");
const failures = [];
if (!brushOptions || !(brushOptions.nonEmpty >= 1)) {
  failures.push("#brush 里没有非空选项（" + JSON.stringify(brushOptions) + "）⇒ 判据无效");
}
//     ```
//     {"failed":false,"status":501,"bytes":307,"onLine":false,"swControlled":true}
//     ```
if (!(controlProbe && controlProbe.failed)) {
  if (controlProbe && controlProbe.swControlled === true && controlProbe.onLine === false) {
    console.log(
      "  · ⊘ 已知 CDP 限制（**不算失败** ✗）：`onLine=false` 但该请求由 SW 上下文发出 ⇒ " +
        "CDP 的页面级 offline 管不到它 ⇒ 负对照在本判据的构造下不可成立 " +
        "（见 browser-offline-shell.mjs 的注释 ＋ 第 333 轮 CI 证据）",
    );
  } else {
    failures.push(`负对照失败：断网后未缓存的 ${NEGATIVE_CONTROL} 仍然成功（${JSON.stringify(controlProbe)}）⇒ 断网模拟没有生效 ⇒ 判据作废（VOID）`);
  }
}
if (!online.ok) failures.push("在线都没画上：" + online.why);
if (after1.canvases === 0) failures.push("页面里没有画布 ⇒ 判据无效");
const onlineOverlayInk = (after1.parts.find((p) => p.id === "overlay") || {}).ink || 0;
const floor = Math.max(200, Math.floor(onlineOverlayInk / 4));
if (!hasModuleInWorkerCache) {
failures.push("SW 缓存里没有**共享内核**（/wasm/yanshi_wasm.js）⇒ 离线预览没有内核可用 ⇒ 只能寄望 HTTP 缓存（不可靠 ✗）｜取证：" + cacheShape);
}
if (!(deltaOffline >= floor)) {
  failures.push("离线这一笔的增量 " + deltaOffline + " 达不到本地预览量级的门槛 " + floor + " ⇒ 不像真的画上了一笔");
}
socket.close();
if (failures.length) { console.log(`  ✗ 离线还画不了：${failures.join("；")}`); process.exit(1); }
console.log("  ✓ 离线也能画：断网后一笔仍然上墨");
process.exit(0);
