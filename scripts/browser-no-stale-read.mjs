#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
const url = process.argv[2];
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-no-stale-read.mjs <viewer-url> [cdpPort]"); process.exit(2); }
const parsed = new URL(url);
const doc = parsed.searchParams.get("doc"), token = parsed.searchParams.get("token");
const post = async (tool, args) => (await fetch(`${parsed.origin}/api/tools?doc=${doc}&token=${token}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ tool, arguments: args }),
})).json();
const SAMPLER = `(() => {
  const nodes = Array.from(document.querySelectorAll("img, canvas")).filter((n) => { const b = n.getBoundingClientRect(); return b.width >= 64 && b.height >= 64; });
  const board = nodes.find((n) => n.id === "board") || nodes[0];
  if (!board) return { error: "没有画板" };
  const off = document.createElement("canvas");
  off.width = board.width; off.height = board.height;
  const ctx = off.getContext("2d");
  try { ctx.drawImage(board, 0, 0); } catch (error) { return { error: "drawImage 失败" }; }
  const data = ctx.getImageData(0, 0, off.width, off.height).data;
  let dark = 0;
  for (let i = 0; i < data.length; i += 4) if (data[i + 3] > 32 && data[i] < 140 && data[i + 1] < 140 && data[i + 2] < 140) dark += 1;
  return { dark, width: off.width, height: off.height };
})()`;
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
let nextId = 1; const pending = new Map(); const seen = [];
socket.onmessage = (event) => { const m = JSON.parse(event.data);
  if (m.method === "Network.requestWillBeSent") seen.push(m.params.request.url);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); } };
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) => new Promise((resolve) => { const id = nextId++; pending.set(id, resolve); socket.send(JSON.stringify({ id, method, params: params || {} })); });
const evaluate = async (expr) => (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result?.result?.value;
await send("Runtime.enable"); await send("Page.enable"); await send("Network.enable");
const waitReady = async () => {
  for (let i = 0; i < 40; i++) {
    await sleep(300);
    try { if (await evaluate('document.readyState === "complete" && !!document.getElementById("board")')) { await sleep(800); return; } } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
  }
};
const load = async () => { await send("Page.navigate", { url }); await waitReady(); return await evaluate(SAMPLER); };

await post("create_layer", { layer_id: "layer_default", name: "l" });
await post("brush_stroke", { layer_id: "layer_default", brush: "classic-brush", size: 24, color: { r: 10, g: 10, b: 10, a: 255 }, points: [[50, 70, 0.8], [110, 70, 0.8]] });
const first = await load();
console.log("  第一次（一笔）：" + JSON.stringify(first));
const added = await post("brush_stroke", { layer_id: "layer_default", brush: "classic-brush", size: 24, color: { r: 10, g: 10, b: 10, a: 255 }, points: [[50, 160, 0.8], [110, 160, 0.8]] });
if (added.ok !== true) { console.log("  ✗ 第二次落笔失败 ⇒ 判据无效 ⇒ " + JSON.stringify(added.context || added.error_code)); socket.close(); process.exit(1); }
seen.length = 0;
const second = await load();
console.log("  第二次（两笔）：" + JSON.stringify(second));
const stateRequests = seen.filter((u) => /\/api\/(tools\/)?(get_document|list_objects|list_layers|atoms)/.test(u)).length;
console.log(`  重载期间"状态类"请求数 = ${stateRequests}（**必须 > 0** ✓ —— 走缓存就不会有 ✓）`);
const failures = [];
if (!first || first.error || !second || second.error) failures.push("取样失败 ⇒ 判据无效 ✗");
else {
  if (second.dark <= first.dark) failures.push(`重载后墨量没增加（${second.dark} ≤ ${first.dark}）⇒ **读到旧状态（脏读）** ✗`);
  if (stateRequests === 0) failures.push("重载期间**没有任何状态请求走网络** ⇒ 可变读被写成了本地优先 ⇒ **脏读风险** ✗");
}
if (failures.length) { console.log("  ✗ " + failures.join("；")); socket.close(); process.exit(1); }
console.log("  ✓ 不脏读：重载后看到新墨，且状态确实走网络");
socket.close();
process.exit(0);
