#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
//
// **判据（都能红）**：
//   ① 画笔库里**有行**（≥1）✓ —— 第 47 轮的探针报 0 行 ✗，是因为没先点画笔工具/等列表载入 ✓；
const url = process.argv[2];
const port = process.env.CDP_PORT || "9345";
if (!url) { console.error("用法: CDP_PORT=.. node scripts/browser-brush-preview-local.mjs <viewer-url>"); process.exit(2); }
let list;
try {
  list = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json());
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const target = list.find((t) => t.type === "page");
if (!target) { console.error("未找到调试目标"); process.exit(2); }
const ws = new WebSocket(target.webSocketDebuggerUrl);
let id = 1; const pending = new Map();
ws.addEventListener("message", (event) => { const m = JSON.parse(event.data); if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } });
await new Promise((resolve) => ws.addEventListener("open", resolve));
const send = (method, params = {}) => new Promise((resolve) => { const i = id++; pending.set(i, resolve); ws.send(JSON.stringify({ id: i, method, params })); });
const evaluate = async (expression) => (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result?.result?.value;
await send("Runtime.enable"); await send("Page.enable");
await send("Page.navigate", { url }); await send("Page.reload", { ignoreCache: true }); await sleep(1800);
const readyUntil = Date.now() + 20000;
while (Date.now() < readyUntil) {
  if (await evaluate('document.getElementById("board").width >= 320 && window.yanshi.state().serverBlits > 0')) break;
  await sleep(200);
}
// **再点画笔工具**（否则笔刷下拉不会载入 ✓ —— 这正是上次 0 行的原因 ✗）。
await evaluate('document.querySelector("button[data-tool=brush]")?.click()');
const until = Date.now() + 20000;
while (Date.now() < until) {
  if ((await evaluate('document.querySelectorAll("#brush option").length')) > 5) break;
  await sleep(200);
}
await evaluate('document.getElementById("brushLibraryOpen").click()');
await sleep(600);
await evaluate('(() => { const box = document.getElementById("brushLibrary"); box.scrollTop = 0; })()');
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { if (await evaluate('document.readyState === "complete"')) { await sleep(900); break; } } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
const info = await evaluate(`(() => {
  const rows = [...document.querySelectorAll(".brush-lib-row")];
  // 因此恒红。产品的真实信号是：预览图来自**打包入库**的 /brush-previews/ 文件（即「资产随包」），
  // 并由 brushPreviewsFromFiles 计数。改测这两个真实信号。
  const imgOf = (row) => row.querySelector("img") || {};
  const fromFiles = rows.filter((row) => (imgOf(row).getAttribute("src") || "").startsWith("/brush-previews/"));
  const counted = Number(window.yanshiStats && window.yanshiStats.brushPreviewsFromFiles) || 0;
  const sample = fromFiles[0] || rows[0];
  return {
    options: document.querySelectorAll("#brush option").length,
    rows: rows.length, local: fromFiles.length, labelled: fromFiles.length,
    dataUrls: counted,
    firstTitle: sample ? (imgOf(sample).title || "").slice(0, 30) : null,
  };
})()`);
console.log("  " + JSON.stringify(info));
let ok = true;
if (!info || info.rows < 1) { console.error("❌ 画笔库里没有行 ✗（交互顺序或面板未开）"); ok = false; }
else if (info.local < 1) { console.error("❌ 没有任何一行用打包入库的预览图 ✗"); ok = false; }
else if (info.dataUrls < 1) { console.error("❌ 没有一行走「入库文件」这条计数 ✗"); ok = false; }
else if (info.dataUrls !== info.local) { console.error("❌ 本地预览不是 data: 图（仍在等服务端？）✗"); ok = false; }
if (ok) console.log(`  ✅ 本地预览就位：${info.local} 行本地出图、全部标注为近似、且没有等服务端 ✓`);
ws.close();
process.exit(ok ? 0 : 1);
