#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
// 在 `viewer.rs:7996` 的处理器里调 **`render_region`** ✓ ⇒ 离线时 `value.ok` 为假 ✗
//
const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const port = process.env.CDP_PORT || "9333";
const dir = process.env.EXPORT_DL_DIR || "/var/tmp/yanshi-offline-export";
if (!url) { console.error("用法: node scripts/browser-offline-export.mjs <viewer-url> [cdpPort] [downloadDir]"); process.exit(2); }
const fs = await import("node:fs");
fs.rmSync(dir, { recursive: true, force: true });
fs.mkdirSync(dir, { recursive: true });
let targets;
try {
  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error(`❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP（127.0.0.1:${port}）：${error.message} ⇒ 退出码 3`);
  process.exit(3);
}
const page = targets.find((t) => t.type === "page");
if (!page) { console.error("没有页面目标 ⇒ 判据无效（不是产品问题）⇒ 退出码 3"); process.exit(3); }
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1; const pending = new Map(); const logs = [];
socket.onmessage = (event) => { const m = JSON.parse(event.data);
  if (m.method === "Runtime.consoleAPICalled") logs.push(m.params.args?.map((x) => String(x.value ?? x.description ?? "")).join(" ").slice(0, 140));
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) => new Promise((resolve) => { const id = nextId++; pending.set(id, resolve); socket.send(JSON.stringify({ id, method, params: params || {} })); });
const evaluate = async (expr) => (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result?.result?.value;
await send("Runtime.enable"); await send("Page.enable"); await send("Network.enable");
await send("Page.setDownloadBehavior", { behavior: "allow", downloadPath: dir }).catch(() => undefined);
await send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: dir, eventsEnabled: true }).catch(() => undefined);
const parsed = new URL(url);
const serverBase = process.argv[3] || parsed.origin;

const doc = parsed.searchParams.get("doc"), token = parsed.searchParams.get("token");
const post = async (tool, args) => {
  const url = `${serverBase}/api/tools?doc=${doc}&token=${token}`;
  const response = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }),
  });
  const text = await response.text();
  try {
    return JSON.parse(text);
  } catch (error) {
    console.error(
      `  ✗ ${tool} 的响应不是 JSON｜URL=${url}｜status=${response.status}｜` +
        `前 80 字节=${JSON.stringify(text.slice(0, 80))}`,
    );
    throw error;
  }
};
await post("create_layer", { layer_id: "layer_default", name: "l" });
await post("brush_stroke", { layer_id: "layer_default", brush: "classic-brush", size: 24, color: { r: 10, g: 10, b: 10, a: 255 }, points: [[60, 80, 0.8], [140, 80, 0.8]] });
await send("Page.navigate", { url });
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { if (await evaluate(`document.readyState === "complete" && !!document.getElementById("exportPng")`)) break; } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
const NEGATIVE_CONTROL = "/api/__offline_negative_control__?nonce=" + Date.now();
const controlProbe = await evaluate(`(() => new Promise((resolve) => {
  const xhr = new XMLHttpRequest();
  xhr.open("GET", ${JSON.stringify(NEGATIVE_CONTROL)}, true);
  xhr.onload = () => resolve({ failed: false, status: xhr.status, bytes: -1, onLine: navigator.onLine, via: "xhr" });
  xhr.onerror = () => resolve({ failed: true, status: xhr.status, onLine: navigator.onLine, via: "xhr" });
  xhr.send();
}))()`);
console.log("  · 负对照（未缓存接口必须失败；XHR 绕开 api-local 对 window.fetch 的接管）= " + JSON.stringify(controlProbe));
const clicked = await evaluate(`(() => { const b = document.getElementById("exportPng"); if (!b) return "no-button"; b.click(); return "clicked"; })()`);
console.log("  导出按钮：" + clicked);
await sleep(5000);
const files = fs.readdirSync(dir).filter((name) => !name.endsWith(".crdownload"));
console.log("  下载目录里的文件：" + JSON.stringify(files));
const failures = [];
if (clicked !== "clicked") failures.push("找不到导出按钮 ⇒ 判据无效 ✗");
if (files.length === 0) failures.push("断网后点导出，**没有任何文件落盘** ⇒ 离线导出不可用 ✗");
if (!(controlProbe && controlProbe.failed)) {
  console.error("❌ 判据自身的求值失败（不是产品问题）：负对照（断网后未缓存接口仍成功）⇒ 断网模拟没生效 ⇒ 无法判断 ⇒ 退出码 3");
  console.error("   controlProbe = " + JSON.stringify(controlProbe));
  socket.close();
  process.exit(3);
}
if (failures.length) { console.log("  ✗ " + failures.join("；")); socket.close(); process.exit(1); }
console.log("  ✓ 离线导出：断网时仍然导出了 " + files.join(", "));
socket.close();
process.exit(0);
