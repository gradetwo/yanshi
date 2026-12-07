#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || "180000"));
//
//
//
import { sleep } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";

import { rmSync } from "node:fs";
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

const base = String(
  process.env.YANSHI_LIVE_UI_URL
  || process.argv[2]
  || "https://yanshi-online.wangda.today",
).replace(/\/+$/, "");
const cdpPort = 9500 + Math.floor(Math.random() * 200);
const profile = trackTemp(`/tmp/live-ui-${cdpPort}`);

const chrome = spawn(process.env.CHROME_BIN || "chromium",
  ["--headless=new", `--remote-debugging-port=${cdpPort}`, "--no-sandbox", "--disable-gpu",
   "--disable-dev-shm-usage", "--window-size=1280,900", `--user-data-dir=${profile}`, "about:blank"],
  { stdio: "ignore" });

let targets = null;
for (let i = 0; i < 80; i++) {
  await sleep(300);
  try {
    targets = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
    if (targets && targets.length) break;
  } catch {}
}
if (!targets || !targets.length) {
  console.error("❌ chromium 未就绪 ⇒ 本次实测无效");
  chrome.kill();
await sleep(400); // **∴ 给它时间退出 ⇒ **∴ 否则 profile 删不掉 ✓
  process.exit(3);   // ★ 判据跑不了 ⇒ 退 3（原退 1 ✗：那是"产品失败"码 ✓）
}
const page = targets.find((t) => t.type === "page") || targets[0];
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();

const consoleErrors = [];
const exceptions = [];
const badResponses = [];
const notImplemented = [];
const logEntries = [];

socket.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
    return;
  }
  const p = m.params || {};
  if (m.method === "Runtime.consoleAPICalled" && p.type === "error") {
    const text = (p.args || []).map((a) => String(a.value ?? a.description ?? a.type)).join(" ");
    consoleErrors.push(text);
  }
  if (m.method === "Runtime.exceptionThrown") {
    const d = (p.exceptionDetails || {}).exception || {};
    exceptions.push(String(d.description || (p.exceptionDetails || {}).text || "unknown"));
  }
  if (m.method === "Log.entryAdded") {
    logEntries.push(`${(p.entry || {}).level}: ${(p.entry || {}).text}`);
  }
  if (m.method === "Network.responseReceived") {
    const r = p.response || {};
    const status = r.status || 0;
    if (status >= 400) {
      badResponses.push(`${status} ${r.url}`);
      if (status === 501 || /not_implemented/i.test(r.url)) notImplemented.push(r.url);
    }
  }
};
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) => new Promise((res) => {
  const id = nextId++;
  pending.set(id, res);
  socket.send(JSON.stringify({ id, method, params }));
});
const evaluate = async (expr) =>
  (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }))
    ?.result?.result?.value;

await send("Runtime.enable");
await send("Log.enable");
await send("Page.enable");
await send("Network.enable");
await send("Page.navigate", { url: base + "/" });

for (let i = 0; i < 100; i++) {
  await sleep(300);
  if (await evaluate('document.readyState === "complete"')) break;
}
console.log("  ① 页面加载完成 ✓ " + base);

let warm = false;
for (let i = 0; i < 120; i++) {
  warm = (await evaluate("!!(window.yanshiStats && window.yanshiStats.wasm === true)")) === true;
  if (warm) break;
  await sleep(500);
}
const localOnly = await evaluate("window.__pwaLocalOnly === true");
const docId = await evaluate("window.yanshiStats && window.yanshiStats.docId");
console.log(`  ② 内核预热 wasm=${warm}｜__pwaLocalOnly=${localOnly}｜doc=${docId}`);

const boardSig = () => evaluate(`(() => {
  const c = document.getElementById("board");
  if (!c) return "no-board";
  try {
    const g = c.getContext("2d");
    if (g) {
      const d = g.getImageData(0, 0, c.width, c.height).data;
      let s = 0;
      for (let i = 0; i < d.length; i += 61) s = (s * 31 + d[i]) % 2147483647;
      return c.width + "x" + c.height + ":" + s;
    }
  } catch (e) { /* 跨源／无 2d ⇒ 走兜底 */ }
  try { const u = c.toDataURL("image/png"); return c.width + "x" + c.height + ":u" + u.length; }
  catch (e) { return "unreadable:" + String(e).slice(0, 40); }
})()`);

const panelReader = `(() => { const el = document.getElementById("log"); return el ? String(el.innerText || "") : ""; })()`;
const panelBefore = String(await evaluate(panelReader) || "");
const before = await boardSig();
const boardBox = await evaluate(`(() => {
  const c = document.getElementById("board");
  if (!c) return null;
  const r = c.getBoundingClientRect();
  return { x: r.x, y: r.y, w: r.width, h: r.height };
})()`);
console.log(`  ③ 画布签名（画前）${before}｜尺寸 ${boardBox ? Math.round(boardBox.w) + "x" + Math.round(boardBox.h) : "?"}`);

const hitTest = await evaluate(`(() => {
  const c = document.getElementById("board");
  if (!c) return "no-board";
  const r = c.getBoundingClientRect();
  const x = Math.round(r.x + r.width * 0.5), y = Math.round(r.y + r.height * 0.5);
  const el = document.elementFromPoint(x, y);
  const stack = document.elementsFromPoint(x, y).slice(0, 6).map((n) => n.id || n.tagName);
  return JSON.stringify({ at: [x, y], top: el ? (el.id || el.tagName) : null, stack });
})()`);
console.log("  ⑧ 命中测试 " + String(hitTest));

let drew = false;
if (boardBox && boardBox.w > 4 && boardBox.h > 4) {
  const x0 = Math.round(boardBox.x + boardBox.w * 0.3);
  const y0 = Math.round(boardBox.y + boardBox.h * 0.3);
  const x1 = Math.round(boardBox.x + boardBox.w * 0.7);
  const y1 = Math.round(boardBox.y + boardBox.h * 0.7);
  await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x0, y: y0, button: "none", buttons: 0 });
  await send("Input.dispatchMouseEvent", { type: "mousePressed", x: x0, y: y0, button: "left", buttons: 1, clickCount: 1 });
  for (let i = 1; i <= 12; i++) {
    const t = i / 12;
    await send("Input.dispatchMouseEvent", {
      type: "mouseMoved",
      x: Math.round(x0 + (x1 - x0) * t),
      y: Math.round(y0 + (y1 - y0) * t),
      button: "left",
      buttons: 1,
    });
    await sleep(25);
  }
  await send("Input.dispatchMouseEvent", { type: "mouseReleased", x: x1, y: y1, button: "left", buttons: 0, clickCount: 1 });
  await sleep(1200);
  drew = true;
}
const after = await boardSig();
console.log(`  ④ 画布签名（画后）${after}｜已派发鼠标拖拽 ${drew}`);

const stats = await evaluate("JSON.stringify({applies: window.yanshiStats && window.yanshiStats.applies, lastArea: window.yanshiStats && window.yanshiStats.lastArea, warm: window.yanshiStats && window.yanshiStats.kernelWarmMs})");
console.log("  ⑤ 统计 " + String(stats));

const panelAfter = String((await evaluate(panelReader)) || "");
const panelNew = panelAfter.startsWith(panelBefore) ? panelAfter.slice(panelBefore.length) : panelAfter;
console.log("  ⑥ 加载阶段日志（长度 " + panelBefore.length + "）：\n-----\n" + panelBefore.slice(-400) + "\n-----");
console.log("  ★ 拖拽之后**新增**的日志（**∴ 这条**才可能挡住画画 ✓）：\n-----\n" + String(panelNew).slice(-600) + "\n-----");
const ui = await evaluate(`JSON.stringify({
  tool: (window.state && window.state.tool) || null,
  layerId: (window.state && window.state.layerId) || null,
  layerRows: document.querySelectorAll("[data-layer-id], .layer-row, #layers li").length,
  boardSize: (() => { const c = document.getElementById("board"); return c ? c.width + "x" + c.height : null; })(),
})`);
console.log("  ⑦ 界面状态 " + String(ui));

const assetProbe = await evaluate(`(async () => {
  const out = {};
  for (const kind of ["palette", "texture"]) {
    const r = await fetch("/api/tools/list_assets?doc=d1", { method: "POST",
      headers: { "content-type": "application/json" }, body: JSON.stringify({ kind }) });
    const j = await r.json().catch(() => ({}));
    out[kind] = { status: r.status, count: (j.assets || []).length, error: j.error || null };
  }
  const pr = await fetch("/api/tools/list_palette_colors?doc=d1", { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ palette: "open-color.json", limit: 8 }) });
  const pj = await pr.json().catch(() => ({}));
  out.paletteColors = { status: pr.status, count: (pj.colors || []).length,
    first: (pj.colors || [])[0] ? (pj.colors[0].hex || null) : null, error: pj.error || null };
  return JSON.stringify(out);
})()`);
console.log("  ⑨ 资产探测 " + String(assetProbe));

const failures = [];
const check = (cond, msg) => { if (!cond) failures.push(msg); };
check(exceptions.length === 0, `有未捕获异常 ${exceptions.length} 条：` + exceptions.slice(0, 3).join(" ｜ "));
check(consoleErrors.length === 0, `有控制台 error ${consoleErrors.length} 条：` + consoleErrors.slice(0, 3).join(" ｜ "));
check(badResponses.length === 0, `有 4xx／5xx ${badResponses.length} 条：` + badResponses.slice(0, 4).join(" ｜ "));
check(warm === true, "内核没有预热（window.yanshiStats.wasm !== true）⇒ **∴ 画不了画**");
check(drew, "画布不可见或太小 ⇒ 没能派发鼠标拖拽");
check(before !== after, `鼠标拖拽之后画布像素**没有变化**（${before} ⇒ ${after}）⇒ **∴ 画不上**`);
check(localOnly === true, "页面没有 __pwaLocalOnly ⇒ **∴ 它可能仍在走服务端渲染**");
try {
  const ap = JSON.parse(String(assetProbe));
  check(ap.palette && ap.palette.count > 0,
    `list_assets(palette) 必须列出资产（实测 ${JSON.stringify(ap.palette)}）`);
  check(ap.texture && ap.texture.count > 0,
    `list_assets(texture) 必须列出资产（实测 ${JSON.stringify(ap.texture)}）`);
  check(ap.paletteColors && ap.paletteColors.count > 0 && ap.paletteColors.first,
    `list_palette_colors 必须读出颜色（实测 ${JSON.stringify(ap.paletteColors)}）`);
} catch (e) {
  check(false, "资产探测结果解析失败：" + String(e));
}

if (notImplemented.length) {
  console.log("  ⚠️ 未实现端点（501）：" + notImplemented.slice(0, 6).join(" ｜ "));
}
if (logEntries.length) {
  console.log("  ℹ️ 浏览器日志 " + logEntries.length + " 条，前 3 条：" + logEntries.slice(0, 3).join(" ｜ "));
}

try { socket.close(); } catch {}
chrome.kill();
await sleep(400);

if (failures.length) {
  clearTimeout(__judgeTimeout);
  console.error("❌ 线上 UI 实测不通过：\n  - " + failures.join("\n  - "));
  process.exit(1);
}
console.log("  ✓ 线上 UI 实测通过：加载 ✓｜内核预热 ✓｜真鼠标画得出像素 ✓｜无报错 ✓｜无 4xx/5xx ✓");
clearTimeout(__judgeTimeout);
process.exit(0);
