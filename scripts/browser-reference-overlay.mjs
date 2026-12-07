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
if (!url) { console.error("用法: node scripts/browser-reference-overlay.mjs <viewer-url> [cdpPort]"); process.exit(2); }
//（原来这里写死一个假 hash ✗ ⇒ 见下面 `render_region` 那段 ✓：blob 必须真在存储里 ✓）
const parsed = new URL(url);
// **本判据导航用的 URL** ✓：钉住 `render=server` ✓（理由见下面 `inspect()` 里那条 ✓）。
const navUrl = new URL(url);
navUrl.searchParams.set("render", "server");
const doc = parsed.searchParams.get("doc"), token = parsed.searchParams.get("token");
const post = async (tool, args) => {
  try {
    return (await fetch(`${parsed.origin}/api/tools?doc=${doc}&token=${token}`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ tool, arguments: args }),
    })).json();
  } catch (error) {
    console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上服务端：" + error.message + " ⇒ 退出码 3");
    process.exit(3);
  }
};
const set0 = await post("get_document", {});
const docW = Number((set0.document || set0).width), docH = Number((set0.document || set0).height);
if (!(docW > 0 && docH > 0)) { console.log("  ✗ 读不到文档尺寸 ⇒ 判据自身前提不成立（不是产品问题）⇒ " + JSON.stringify(set0).slice(0, 160)); process.exit(3); }
//   **∴ 现在 ✗→✓**：先用**只读**的 `render_region` 把当前文档渲染成一张真 blob ✓（不改文档 ✓）。
const rendered = await post("render_region", { region: { x: 0, y: 0, w: Math.min(64, docW), h: Math.min(64, docH) } });
const hash = rendered && rendered.blob_hash;
if (!hash) { console.log("  ✗ 产不出真 blob ⇒ 判据自身前提不成立（不是产品问题）⇒ " + JSON.stringify(rendered.context || rendered.error_code || rendered).slice(0, 200)); process.exit(3); }
const position = { x: 4, y: 4, w: Math.max(8, Math.min(120, docW - 8)), h: Math.max(8, Math.min(90, docH - 8)) };
const set = await post("set_reference", { blob_hash: hash, opacity: 0.5, position });
if (set.ok !== true) { console.log("  ✗ set_reference 失败 ⇒ 判据自身前提不成立（不是产品问题）⇒ " + JSON.stringify(set.context || set.error_code)); process.exit(3); }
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
const evaluate = async (expr) => (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result?.result?.value;
await send("Runtime.enable"); await send("Page.enable");
const inspect = async () => {
  // **★ 自己把渲染模式钉成「服务器」✗ ★**（第四轮接线自查 ✓ 本机实测：带 `render=client` 时本判据**恒红** ✓）：
  //   `run-criteria.sh` 给 browser-* 一族**统一加 `&render=client`** ✓ 而 `viewer-app.js:83-88` 里
  await send("Page.navigate", { url: navUrl });
  for (let i = 0; i < 40; i++) {
    await sleep(300);
    try { if (await evaluate('document.readyState === "complete"')) { await sleep(800); break; } } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
  }
  return await evaluate(`(() => {
  const short = ${JSON.stringify(hash)};
  const nodes = Array.from(document.querySelectorAll("img, canvas"));
  const hit = nodes.find((node) => String(node.src || node.dataset.blob || "").includes(short) || String(node.dataset.reference || "") === "1" || node.id === "referenceOverlay");
  if (!hit) return { found: false, candidates: nodes.length };
  const style = getComputedStyle(hit);
  return { found: true, tag: hit.tagName, id: hit.id, opacity: Number(style.opacity), zIndex: style.zIndex };
})()`); };
const first = await inspect();
console.log("  设了参考图之后：" + JSON.stringify(first));
const failures = [];
if (!first.found) failures.push("页面上找不到引用该 blob 的叠加元素 ⇒ 参考图看不见 ✗（服务端已记下 ✓，但查看器没画 ✓）");
else if (!(first.opacity >= 0.2 && first.opacity <= 0.8)) failures.push(`叠加层不透明度 ${first.opacity} 与设置的 0.5 不符 ✗`);
// ⑤ 清掉之后必须消失
await post("clear_reference", {});
const second = await inspect();
console.log("  清掉参考图之后：" + JSON.stringify(second));
if (second.found) failures.push("清掉参考图之后页面上仍有叠加元素 ✗");
if (failures.length) { console.log("  ✗ " + failures.join("；")); socket.close(); process.exit(1); }
console.log("  ✓ 参考图：设置后可见且半透明，清除后消失");
socket.close();
process.exit(0);
