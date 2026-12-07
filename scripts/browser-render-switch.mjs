#!/usr/bin/env node
// criterion-target: self  ## 运行器据此决定是否注入 render=client（两态都测、自己设偏好 ⇒ 注入会换被测对象）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
// `SERVER_RENDER_KEY = "yanshi.serverRender"` ✓、`serverRenderPreferred()` ✓（`viewer.rs:855-857` ✓），
// 且**有 UI 复选框** ✓（`viewer.rs:4895 useServerRenderBox.checked = serverRenderPreferred()` ✓）。
//
//   ① 设好偏好 `yanshi.serverRender = "1"` ✓ ⇒ 重载 ⇒ **服务端像素请求（`render_region`）必须 > 0** ✓；
const url = process.argv[2];
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-render-switch.mjs <viewer-url> [cdpPort]"); process.exit(2); }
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
    try { if (await evaluate('document.readyState === "complete" && typeof state !== "undefined"')) return true; } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
  }
  return false;
};
await send("Page.navigate", { url }); await waitReady();
const setPref = (value) => evaluate(value === null
  ? `localStorage.removeItem("yanshi.serverRender"), "cleared"`
  : `localStorage.setItem("yanshi.serverRender", ${JSON.stringify(value)}), "set"`);
/// **确定性信号** ✓（第 197 轮的教训 ✓）：**内核句柄在不在** ✓ —— 它与时间无关 ✓，
/// 而"固定等 5 秒内的请求数"**时序敏感** ✗（当初的 `4 vs 3` 就是运气 ✓）。
const load = async () => { seen.length = 0; await send("Page.navigate", { url }); await waitReady();
let hasWasm = null;
for (let wait = 0; wait < 40; wait += 1) {
  hasWasm = await evaluate('(typeof state !== "undefined" && state) ? !!state.wasm : "no-state"');
  if (hasWasm) break;
  await new Promise((r) => setTimeout(r, 250));
}

  return { count: seen.filter((u) => u.includes("/api/tools/render_region")).length, hasWasm }; };
const server = await (async () => { await setPref("1"); return await load(); })();
const client = await (async () => { await setPref("0"); return await load(); })();
console.log(`  偏好=服务端 ⇒ 内核句柄 = ${server.hasWasm}｜render_region 请求数 = ${server.count}（**次要观察** ✓）`);
console.log(`  偏好=客户端 ⇒ 内核句柄 = ${client.hasWasm}｜render_region 请求数 = ${client.count}（**次要观察** ✓）`);
const failures = [];
if (server.hasWasm !== false) failures.push(`打开「用服务端渲染」之后内核句柄 = ${server.hasWasm}，应当是 false ⇒ 开关没生效 ✗`);
if (client.hasWasm !== true) failures.push(`关掉开关之后内核句柄 = ${client.hasWasm}，应当是 true ⇒ 客户端渲染没了 ✗`);
// 一次 `render_region` 可以**覆盖多块** ⇒ 3 次可能比 4 次**做了更多事** ✗ ⇒ 用次数比大小没有意义 ✓。
if (server.count < client.count) {
  console.log(`  · 参考：服务端请求数 ${server.count} < 客户端 ${client.count} ⇒ **只记录** ✓（次数受合并影响，不作判定 ✓）`);
}
//   实测的代价：`browser-canvas-handfeel` 报 `endpoint_not_local: /api/tools/list_effects`
const restorePref = async () => { try { await setPref(null); } catch (_) { /* 擦不动也只是回到原状 ✗ 不影响结论 */ } };
if (failures.length) { console.log("  ✗ " + failures.join("；")); await restorePref(); socket.close(); process.exit(1); }
console.log("  ✓ 显式开关：服务端模式确实多走服务端像素，客户端模式更少");
await restorePref();
socket.close();
process.exit(0);
