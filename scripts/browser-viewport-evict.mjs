// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
//
//
//
//   —— `run-criteria.sh` 自己起（`--remote-debugging-port=$CDP_PORT` ✓），且 **URL 上带 `render=client`** ✓
//
//
// 用法：node scripts/browser-viewport-evict.mjs <viewer-url> [cdpPort]

let url = process.argv[2] || "";
if (!url) {
  console.error("用法: node scripts/browser-viewport-evict.mjs <viewer-url> [cdpPort]");
  process.exit(2);
}
const port = process.env.CDP_PORT || "9333";

{
  const parsedUrl = new URL(url);
  const docId = "ve-" + Date.now().toString(36);
  const created = await fetch(`${parsedUrl.origin}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: docId, width: 1024, height: 1024 }),
  }).then((r) => r.json()).catch(() => ({}));
  if (!created || !created.token) voidRun("建不了自己的 1024×1024 文档（拿不到 token）");
  url = `${parsedUrl.origin}/?doc=${docId}&token=${created.token}&render=client`;
  const call = (tool, args) => fetch(`${parsedUrl.origin}/api/tools/${tool}?doc=${encodeURIComponent(docId)}&token=${encodeURIComponent(created.token)}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
  }).then((r) => r.json()).catch(() => ({}));
  await call("draw_stroke", { layer_id: "layer_default", data: { points: [[80, 80], [944, 944]], size: 56, color: { r: 200, g: 30, b: 60, a: 255 } } });
  await call("draw_stroke", { layer_id: "layer_default", data: { points: [[80, 944], [944, 80]], size: 28, color: { r: 30, g: 90, b: 200, a: 255 } } });
}



function voidRun(reason) {
  console.error(`❌ 判不了：${reason}（这不是产品问题）⇒ 退出码 3`);
  process.exit(3);
}

let page = null;
try {
  const created = await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT" });
  if (created.ok) page = await created.json();
} catch (_) {
  /* 老版本 Chrome 不支持 /json/new ⇒ 落回挑一个 ✓ */
}
if (!page || !page.webSocketDebuggerUrl) {
  let targets;
  try {
    targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  } catch (e) {
    voidRun(`连不上 CDP（http://127.0.0.1:${port}/json/list）：${e && e.message}`);
  }
  page = (targets || []).find((t) => t.type === "page");
}
if (!page || !page.webSocketDebuggerUrl) voidRun("CDP 里没有可用的页面目标");

console.log(`  调试目标：${page.url}｜ws = ${String(page.webSocketDebuggerUrl).slice(0, 60)}`);
const wsUrl = String(page.webSocketDebuggerUrl).replace("://localhost:", "://127.0.0.1:");
const socket = new WebSocket(wsUrl);
const pending = new Map();
//   而监听器写的是 `if (msg.id && pending.has(msg.id))` ✗ ⇒ **0 是 falsy** ✓
let nextId = 1;
//   **症状** ✗：socket **连上了** ✓（`readyState === 1` ✓），但**任何 `send` 都没有回复** ✗
socket.addEventListener("message", async (ev) => {
  let raw = ev.data;
  if (typeof raw !== "string") {
    if (raw && typeof raw.text === "function") raw = await raw.text();
    else raw = Buffer.from(raw).toString("utf8");
  }
  const msg = JSON.parse(raw);
  if (msg.id !== undefined && msg.id !== null && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  }
});
let connected = false;
for (let i = 0; i < 40; i += 1) {
  if (socket.readyState === 1) { connected = true; break; }
  if (socket.readyState === 3) voidRun("WebSocket 已被关闭（readyState = CLOSED）");
  await sleep(250);
}
if (!connected) voidRun(`WebSocket 10 秒内没到 OPEN（readyState = ${socket.readyState}）`);
// **★ `send` 必须带**超时**（2026-10-15 实测修 ✓）★**：原来只等回复 ⇒
const send = (method, params) =>
  Promise.race([
    new Promise((resolve) => {
      const id = nextId++;
      pending.set(id, resolve);
      socket.send(JSON.stringify({ id, method, params: params || {} }));
    }),
    sleep(10000).then(() => {
      voidRun(`CDP \`${method}\` 10 秒内没有回复 ⇒ 判据自身跑不了（已发出 ${nextId} 条）`);
    }),
  ]);

const evaluate = async (expression) => {
  const r = await send("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  });
  if (r.error) voidRun(`CDP 报错：${JSON.stringify(r.error).slice(0, 200)}`);
  const res = r.result || {};
  if (res.exceptionDetails) {
    voidRun(`页面里抛异常：${JSON.stringify(res.exceptionDetails).slice(0, 200)}`);
  }
  return res.result ? res.result.value : undefined;
};

console.log("  连上了 ✓ ⇒ 开 Runtime/Page 并导航");
await send("Runtime.enable");
console.log("    Runtime.enable ✓");
await send("Page.enable");
console.log("    Page.enable ✓");
await send("Page.navigate", { url });
console.log("    Page.navigate ✓");
for (let i = 0; i < 60; i += 1) {
  try {
    if (await evaluate('document.readyState === "complete"')) {
      await sleep(900);
      break;
    }
  } catch (_) {
    /* 还没就绪 */
  }
  await sleep(300);
}

//   `window.__pwaLocalOnly === true`（静态 PWA ✓）或 URL 上的 **`?render=client`** ✓
//   （`viewer-app.js`：`render=client` ⇒ 强制客户端内核 ✓ ⇒ `serverRenderPreferred()` 返回 false ✓）。
const localOnly = await evaluate("window.__pwaLocalOnly === true");
console.log(`  渲染模式：__pwaLocalOnly = ${localOnly}`);

let stats = null;
for (let i = 0; i < 40; i += 1) {
  stats = await evaluate(
    "(() => { const s = window.yanshiStats || {}; return { calls: (window.__kernelStats||{}).calls || 0, ev: s.viewportEvictions || 0, ch: s.viewportChanges || 0 }; })()",
  );
  if (stats && stats.calls > 0) break;
  await sleep(300);
}
if (!stats || !stats.calls) voidRun("本地内核没有起来（__kernelStats.calls 为 0）⇒ 这条线测不到");
console.log(`  内核已就绪：__kernelStats.calls = ${stats.calls}`);

const wiring = await evaluate(
  "(() => { const st = (window.yanshi || {}).state ? window.yanshi.state() : {}; return { docId: st.docId || null, kernelCalls: ((window.__kernelStats||{}).calls)||0 }; })()",
);
console.log(`  接线前置：state.docId = ${JSON.stringify(wiring.docId)}｜内核调用 ${wiring.kernelCalls}`);

const PIXEL_SUM = `(() => {
  const canvases = Array.from(document.querySelectorAll("canvas"));
  const c = canvases.sort((a, b) => b.width * b.height - a.width * a.height)[0];
  if (!c || !c.width || !c.height) return null;
  const g = c.getContext("2d");
  if (!g) return null;
  const d = g.getImageData(0, 0, c.width, c.height).data;
  let sum = 0, ink = 0;
  for (let i = 0; i < d.length; i += 4) {
    sum += d[i] + d[i + 1] + d[i + 2];
    if (d[i + 3] > 8 && (d[i] < 245 || d[i + 1] < 245 || d[i + 2] < 245)) ink += 1;
  }
  return { sum, ink, w: c.width, h: c.height };
})()`;

const before = await evaluate(PIXEL_SUM);
if (!before) voidRun("读不到画布像素（canvas 或 2d 上下文缺失）");
console.log(`  平移前：画布 ${before.w}×${before.h}｜采样像素和 ${before.sum}｜墨 ${before.ink}`);

//
await evaluate(`(() => { const input = document.getElementById("zoomInput");
  if (!input) return false; input.value = "400"; input.dispatchEvent(new Event("change", { bubbles: true }));
  input.blur(); return true; })()`);
await sleep(900);

const viewBefore = await evaluate("((window.yanshi || {}).state ? window.yanshi.state().viewport : null)");
if (!viewBefore) voidRun("读不到 window.yanshi.state().viewport");
console.log(`  放大后视口 = (${viewBefore.x}, ${viewBefore.y}) ${viewBefore.w}×${viewBefore.h}`);
const docW =
  (await evaluate("((window.yanshi || {}).state ? window.yanshi.state().docSize.w : null)")) || 4096;
if (viewBefore.w >= docW && viewBefore.x === 0 && viewBefore.y === 0) {
  voidRun("放大之后视口仍然铺满文档（没有平移余量）⇒ 这条判据此刻测不了 ✗");
}

// 判据：连续 3 次采样相同才算稳定（有界：最多 ~12 秒）。
const settleSum = async () => {
  let prev = null;
  let same = 0;
  for (let i = 0; i < 60; i += 1) {
    const current = await evaluate(PIXEL_SUM);
    if (prev && current && current.sum === prev.sum && current.ink === prev.ink) same += 1;
    else same = 0;
    prev = current;
    if (same >= 6 && i >= 6) return current;
    await sleep(200);
  }
  return prev;
};
const baseSum = await settleSum();
if (!baseSum) voidRun("放大之后读不到画布像素和");
console.log(
  `  平移前基准（**放大后** ✓）：采样像素和 ${baseSum.sum}｜墨 ${baseSum.ink}`,
);

// ③ 选中手形工具并平移 ✓
const picked = await evaluate(
  `(() => { const b = document.querySelector('button[data-tool="pan"]'); if (!b) return null; b.click(); return b.dataset.tool; })()`,
);
if (picked !== "pan") voidRun(`选不到手形工具（实测 ${JSON.stringify(picked)}）`);

//   **症状** ✗：工具选中了 ✓（`data-tool="pan"` ✓），但拖完**视口变更 0 次** ✓、
const box = await evaluate(
  `(() => {
     const cs = Array.from(document.querySelectorAll("canvas"));
     const c = cs.sort((a, b) => b.width * b.height - a.width * a.height)[0];
     if (!c) return null;
     const r = c.getBoundingClientRect();
     return {
       x: Math.round(r.left + r.width / 2),
       y: Math.round(r.top + r.height / 2),
       w: Math.round(r.width),
       h: Math.round(r.height),
     };
   })()`,
);
if (!box) voidRun("拿不到画布的位置");

const DX = -Math.max(24, Math.round((box.w || 400) * 0.6));
const DY = -Math.max(24, Math.round((box.h || 300) * 0.6));

await send("Input.dispatchMouseEvent", { type: "mousePressed", x: box.x, y: box.y, button: "left", buttons: 1, clickCount: 1 });
for (let i = 1; i <= 8; i += 1) {
  await send("Input.dispatchMouseEvent", {
    type: "mouseMoved",
    x: box.x + Math.round((DX * i) / 8),
    y: box.y + Math.round((DY * i) / 8),
    button: "left",
    buttons: 1,
  });
  await sleep(60);
}
const viewFar = await evaluate("((window.yanshi || {}).state ? window.yanshi.state().viewport : null)");
const afterPan = await evaluate(
  "(() => { const s = window.yanshiStats || {}; return { ev: s.viewportEvictions || 0, ch: s.viewportChanges || 0 }; })()",
);
console.log(`  拖到远处：视口 = (${viewFar ? viewFar.x : "?"}, ${viewFar ? viewFar.y : "?"}) ${viewFar ? viewFar.w : "?"}×${viewFar ? viewFar.h : "?"}｜视口变更 ${afterPan.ch} 次｜累计逐出 ${afterPan.ev} 块`);

for (let i = 7; i >= 0; i -= 1) {
  await send("Input.dispatchMouseEvent", {
    type: "mouseMoved",
    x: box.x + Math.round((DX * i) / 8),
    y: box.y + Math.round((DY * i) / 8),
    button: "left",
    buttons: 1,
  });
  await sleep(60);
}
await send("Input.dispatchMouseEvent", {
  type: "mouseReleased",
  x: box.x,
  y: box.y,
  button: "left",
  buttons: 0,
  clickCount: 1,
});
await sleep(600);

// 移回来之后**等稳定**再比（异步渲染可能还在上屏）。
const backSum = await settleSum();
if (!backSum) voidRun("移回来之后读不到画布像素");
console.log(`  移回后：采样像素和 ${backSum.sum}｜墨 ${backSum.ink}`);

const fails = [];
const viewAfter = await evaluate("((window.yanshi || {}).state ? window.yanshi.state().viewport : null)");
const moved = !!viewFar && (viewFar.x !== viewBefore.x || viewFar.y !== viewBefore.y);
const restored = !!viewAfter && viewAfter.x === viewBefore.x && viewAfter.y === viewBefore.y
  && viewAfter.w === viewBefore.w && viewAfter.h === viewBefore.h;
console.log(`  松手后视口 = (${viewAfter ? viewAfter.x : "?"}, ${viewAfter ? viewAfter.y : "?"}) ${viewAfter ? viewAfter.w : "?"}×${viewAfter ? viewAfter.h : "?"}｜拖远时动了 = ${moved}｜回到原位（含尺寸）= ${restored}`);

if (!restored) {
  fails.push(`拖回后视口没有回到原位（before=(${viewBefore.x},${viewBefore.y}) ${viewBefore.w}×${viewBefore.h}`
    + ` after=(${viewAfter ? viewAfter.x : "?"},${viewAfter ? viewAfter.y : "?"}) ${viewAfter ? viewAfter.w : "?"}×${viewAfter ? viewAfter.h : "?"}）`
    + `⇒ ② 的像素比对无效（平移不应改变视口尺寸/位置）`);
}

if (!moved) {
  fails.push(
    `① **视口压根没动** ✗：(${viewBefore.x}, ${viewBefore.y}) ⇒ (${viewAfter ? viewAfter.x : "?"}, ${viewAfter ? viewAfter.y : "?"})` +
      ` ⇒ 这是**判据的驱动**问题（不是产品）✗：平移手势没走到 \`clampViewport\` ✓`,
  );
} else if (!(afterPan.ev > 0)) {
  fails.push(
    `① **没有发生任何逐出** ✗：平移后 \`yanshiStats.viewportEvictions\` = ${afterPan.ev}` +
      `（视口变更 ${afterPan.ch} 次）⇒ \`evict_outside_viewport\` 仍然**没被调用** ✗`,
  );
}
if (baseSum.w !== backSum.w || baseSum.h !== backSum.h) {
  fails.push(`平移前后画布尺寸不同（${baseSum.w}×${baseSum.h} → ${backSum.w}×${backSum.h}）⇒ 像素比对无效（判据必须同尺寸）`);
} else if (baseSum.sum !== backSum.sum) {
  fails.push(
    `② **平移回来之后画面变了** ✗：像素和 ${baseSum.sum} → ${backSum.sum}` +
      `（墨 ${baseSum.ink} → ${backSum.ink}）⇒ 逐出把**还要用的** tile 扔了 ✗（抖动）` +
      `（基准取在**放大之后、平移之前** ✓ —— 放大本身会改变像素和 ✗）`,
  );
}

if (fails.length) {
  console.error("❌ 没通过：");
  for (const f of fails) console.error(`   ${f}`);
  process.exit(1);
}
console.log(
  `✓ 视口淘汰接线成立：平移触发了 ${afterPan.ev} 块逐出 ✓，且移回后画面逐像素一致（${baseSum.sum}）✓`,
);
process.exit(0);
