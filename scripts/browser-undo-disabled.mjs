#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
// 用法：node scripts/browser-undo-disabled.mjs <viewer-url> [cdpPort]
const url = process.argv[2];
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-undo-disabled.mjs <viewer-url> [cdpPort]"); process.exit(2); }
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
await send("Page.navigate", { url });
for (let i = 0; i < 40; i++) {
  await sleep(300);
  try { if (await evaluate('document.readyState === "complete" && !!document.querySelector(\'button[data-tool="undo"]\')')) break; } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
}
const state = await evaluate(`(() => {
  const undo = document.querySelector('button[data-tool="undo"]');
  const redo = document.querySelector('button[data-tool="redo"]');
  return {
    undoDisabled: undo ? undo.disabled : null,
    redoDisabled: redo ? redo.disabled : null,
    stackText: (document.getElementById("last") || {}).textContent || "",
  };
})()`);
console.log("  最新响应里的栈深度：" + JSON.stringify(String(state.stackText).slice(0, 80)));
console.log("  undo.disabled=" + state.undoDisabled + "｜redo.disabled=" + state.redoDisabled);
const failures = [];
if (state.undoDisabled === null || state.redoDisabled === null) failures.push("页面上没有撤销/重做按钮 ⇒ 判据无效");
if (state.undoDisabled !== true) failures.push("空栈/计数未知时「撤销」仍可点（应当 disabled）");
if (state.redoDisabled !== true) failures.push("空栈/计数未知时「重做」仍可点（应当 disabled）");
// ② 覆盖检查 ✓（**问对元素** ✗ —— 我上一版去读 `#last` ✓，那里装的是**工具响应 JSON** ✗、
const counts = await evaluate(`(() => {
  const text = document.body ? document.body.innerText : "";
  const match = text.match(/可撤销\s*(\S+)\s*笔/);
  return match ? match[1] : null;
})()`);
console.log("  页面自称的可撤销数：" + JSON.stringify(counts));
if (counts !== null && counts !== "0" && counts !== "—") {
  failures.push("新文档上却自称可撤销 " + counts + " 笔 ⇒ 覆盖不到目标状态");
}
socket.close();
if (failures.length) { console.log("  ✗ " + failures.join("；")); process.exit(1); }
console.log("  ✓ 空栈/计数未知时，撤销与重做都不可点");
process.exit(0);
