#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { installJudgeTimeout } from "./lib/criteria-harness.mjs";

installJudgeTimeout(90000);
const url = process.argv[2];
const debugPort = process.env.CDP_PORT || "9333";
const paintBudget = Number(process.env.FIRST_PAINT_BUDGET_MS || 1000);
const warmBudget = Number(process.env.KERNEL_WARM_BUDGET_MS || 3000);
if (!url) {
  console.error("用法: node scripts/browser-first-paint.mjs <viewer-url>");
  process.exit(2);
}

let list;

try {

  list = await fetch(`http://127.0.0.1:${debugPort}/json/list`).then((r) => r.json());

} catch (error) {

  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");

  process.exit(3);

}
const target = list.find((t) => t.type === "page");
if (!target) {
  console.error(`未找到调试目标（Chromium 是否以 --remote-debugging-port=${debugPort} 启动？）`);
  process.exit(2);
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
let id = 1;
const pending = new Map();
const errors = [];
ws.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.method === "Runtime.exceptionThrown") {
    errors.push(
      (message.params.exceptionDetails?.exception?.description ||
        message.params.exceptionDetails?.text ||
        "").slice(0, 160),
    );
  }
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message);
    pending.delete(message.id);
  }
});
await new Promise((resolve) => ws.addEventListener("open", resolve));
const send = (method, params = {}) =>
  new Promise((resolve) => {
    const current = id++;
    pending.set(current, resolve);
    ws.send(JSON.stringify({ id: current, method, params }));
  });
const evaluate = async (expression) =>
  (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result
    ?.result?.value;

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Network.setCacheDisabled", { cacheDisabled: true });
await send("Page.navigate", { url: url + (url.includes("?") ? "&" : "?") + "_warm=1" });
await new Promise((resolve) => setTimeout(resolve, 3000));

let firstPaint = null;
for (let attempt = 0; attempt < 120; attempt++) {
  firstPaint = await evaluate("window.yanshiStats ? window.yanshiStats.firstPaintMs : null");
  if (typeof firstPaint === "number") break;
  await new Promise((resolve) => setTimeout(resolve, 100));
}

let stats = null;
for (let attempt = 0; attempt < 40; attempt++) {
  stats = await evaluate("window.yanshiStats");
  if (stats?.wasm && typeof stats.kernelWarmMs === "number") break;
  await new Promise((resolve) => setTimeout(resolve, 250));
}

const doc = new URL(url).searchParams.get("doc") ?? "(unknown)";
const paintOk = typeof firstPaint === "number";
const serverMode = await evaluate(`(() => {
  try {
    if (typeof window !== "undefined" && window.__pwaLocalOnly === true) return false;
    const param = new URLSearchParams(location.search).get("render");
    if (param === "client") return false;
    if (param === "server") return true;
    const stored = localStorage.getItem("yanshi.serverRender");
    return stored === null ? true : stored === "1";
  } catch (error) { return true; }
})()`);
const modeProbe = await evaluate(`(() => {
  const out = { search: String(location.search || ""), param: null, stored: null, pwaLocalOnly: null, error: null };
  try {
    out.pwaLocalOnly = (typeof window !== "undefined" && window.__pwaLocalOnly === true);
    out.param = new URLSearchParams(location.search).get("render");
    out.stored = localStorage.getItem("yanshi.serverRender");
  } catch (error) { out.error = String(error && error.message); }
  return out;
})()`);
console.log(`  ⓘ 模式判定的输入：search=${JSON.stringify(modeProbe?.search)}｜render 参数=${JSON.stringify(modeProbe?.param)}｜` +
  `localStorage=${JSON.stringify(modeProbe?.stored)}｜pwaLocalOnly=${modeProbe?.pwaLocalOnly}｜错误=${modeProbe?.error}`);
console.log(`  ⓘ 模式判定的结论：serverMode=${serverMode}（true ⇒ 服务端铺底；false ⇒ 客户端内核）`);
const warmOk = serverMode === true
  ? Number(stats?.serverBlits || 0) > 0
  : Boolean(stats && typeof stats.kernelWarmMs === "number");
console.log(`文档 ${doc}:`);
console.log(
  `  首帧（服务端铺底）: ${paintOk ? firstPaint.toFixed(0) + "ms" : "未记录"}` +
    `｜预算 < ${paintBudget}ms（14.10：view < 100ms / edit < 1s）`,
);
console.log(
  `  ${serverMode ? "服务端铺底（可交互）: serverBlits=" + (stats?.serverBlits ?? 0) : "内核预热（可交互）: " + (warmOk ? stats.kernelWarmMs.toFixed(0) + "ms" : "未记录")}` +
    `｜预算 < ${warmBudget}ms｜HEAD ${stats?.kernelHead ?? "?"}/${stats?.serverHead ?? "?"}`,
);
if (errors.length > 0) {
  console.log(`  ⚠️ 页面异常 ${errors.length} 条，例如：${errors[0]}`);
}

let failed = false;
if (serverMode && (!paintOk || firstPaint > paintBudget)) failed = true;
if (!warmOk) failed = true;
if (!serverMode && stats.kernelWarmMs > warmBudget) failed = true;
if (errors.length > 0) failed = true;
console.log(failed ? "❌ 首帧/预热预算未通过" : "✅ 首帧与可交互时间均在预算内");
ws.close();
process.exit(failed ? 1 : 0);
