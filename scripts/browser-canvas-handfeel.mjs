#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
//
// 用法：node scripts/browser-canvas-handfeel.mjs "http://127.0.0.1:<port>/?doc=<id>&token=<token>"
const url = process.argv[2];
const debugPort = process.env.CDP_PORT || "9333";
const shotsDir = process.env.SHOT_DIR || "/tmp/yanshi-handfeel";
if (!url) {
  console.error("用法: node scripts/browser-canvas-handfeel.mjs <viewer-url>");
  process.exit(2);
}
let list;
try {
  list = await fetch(`http://127.0.0.1:${debugPort}/json/list`).then((r) => r.json());
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const viewerBase = url.split("?")[0];
const target =
  list.find((t) => t.type === "page" && t.url.startsWith(viewerBase)) ||
  list.find((t) => t.type === "page");
if (!target) {
  console.error(`未找到调试目标（Chromium 是否以 --remote-debugging-port=${debugPort} 启动？）`);
  process.exit(2);
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
let id = 1;
const pending = new Map();
const consoleLines = [];
ws.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.method === "Runtime.consoleAPICalled") {
    consoleLines.push((message.params.args || []).map((a) => a.value ?? "").join(" "));
  }
  if (message.method === "Runtime.exceptionThrown") {
    const details = message.params.exceptionDetails || {};
    consoleLines.push("exception: " + (details.exception?.description || details.text || ""));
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
const WAIT_MS = Number(process.env.YANSHI_WAIT_MS || 120000);
const waitFor = async (expression, label, timeoutMs = WAIT_MS) => {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    if (await evaluate(expression)) return true;
    await sleep(150);
  }
  console.error(`  ⏱ 等待超时：${label}`);
  return false;
};
const capture = async (name) => {
  const shot = await send("Page.captureScreenshot", { format: "png" });
  const data = shot.result?.data;
  if (!data) return null;
  const fs = await import("node:fs/promises");
  await fs.mkdir(shotsDir, { recursive: true });
  const path = `${shotsDir}/${name}.png`;
  await fs.writeFile(path, Buffer.from(data, "base64"));
  return path;
};

await send("Runtime.enable");
await send("Page.enable");
await send("Page.navigate", { url });
await send("Page.reload", { ignoreCache: true }); // **必须忽略缓存** ✓（见 scripts/README.md ✓）
if (!(await waitFor("typeof window.yanshi === 'object' && !!document.getElementById('board')", "查看器就绪"))) {
  process.exit(3);
}

const beforeWheel = await evaluate(`(() => {
  const s = window.yanshi.state();
  return { scale: s.zoom, userZoom: s.userZoom, viewport: s.viewport || null };
})()`);
await evaluate(`(() => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  board.dispatchEvent(new WheelEvent("wheel", {
    bubbles: true, cancelable: true, deltaY: -600,
    clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
  }));
})()`);
await sleep(500);
const afterWheel = await evaluate(`(() => {
  const s = window.yanshi.state();
  return { scale: s.zoom, userZoom: s.userZoom, viewport: s.viewport || null };
})()`);
const panned =
  beforeWheel.viewport && afterWheel.viewport
    ? Math.abs(afterWheel.viewport.x - beforeWheel.viewport.x) +
      Math.abs(afterWheel.viewport.y - beforeWheel.viewport.y)
    : null;
console.log(
  `  ① 滚轮：displayScale ${beforeWheel.scale} → ${afterWheel.scale}` +
    `（用户缩放 ${beforeWheel.userZoom} → ${afterWheel.userZoom}，视口位移 ${panned === null ? "?" : panned}）`,
);
if (afterWheel.userZoom !== beforeWheel.userZoom) {
  console.error("❌ 滚轮改变了缩放 ⇒ 触摸板/滚轮误触又会放大缩小 ✗");
  await capture("wheel-zoomed-failed");
  process.exit(1);
}
const shotWheel = await capture("wheel-pans-not-zooms");

const layoutSnapshot = async () =>
  evaluate(`(() => {
    const b = document.getElementById("board");
    if (!b) return undefined;
    const r = b.getBoundingClientRect();
    const s = window.yanshi.state();
    const d = s.docSize || {};
    return [Math.round(r.width), Math.round(r.height), d.w ?? null, d.h ?? null, s.zoom].join("|");
  })()`);
{
  let prev;
  let stable = false;
  const until = Date.now() + 8000;
  while (Date.now() < until) {
    const cur = await layoutSnapshot();
    if (cur !== undefined && cur === prev) {
      stable = true;
      break;
    }
    if (cur !== undefined) prev = cur;
    await sleep(300);
  }
  if (!stable) console.log("  ② 前置：布局 8 秒内未稳定，仍按原流程继续断言（超时不是产品失败，断言仍是裁判）");
}
await evaluate(`(() => {
  const box = document.getElementById("zoomInput");
  box.value = "300";
  box.dispatchEvent(new Event("change", { bubbles: true }));
})()`);
await waitFor("window.yanshi.state().zoom > 2.5", "缩放输入生效", 8000);
const afterInput = await evaluate("window.yanshi.state().zoom");
const zoomDiag = await evaluate(`(() => {
  const s = window.yanshi.state();
  return { zoom: s.zoom, userZoom: s.userZoom, box: (document.getElementById("zoomInput") || {}).value,
           label: (document.getElementById("zoom") || {}).textContent,
           board: (() => { const r = document.getElementById("board").getBoundingClientRect();
                           return { w: Math.round(r.width), h: Math.round(r.height) }; })(),
           doc: s.docSize || null };
})()`);
console.log("  ② 诊断：" + JSON.stringify(zoomDiag));
console.log(`  ② 输入 300% ⇒ displayScale ${afterInput}`);
if (!(afterInput > 2.5 && afterInput < 3.6)) {
  console.error(`❌ 输入 300% 没有把显示比例调到约 3.0（实测 ${afterInput}）`);
  await capture("zoom-input-failed");
  process.exit(1);
}

const viewportBeforePan = await evaluate("window.yanshi.state()");
await evaluate(`(() => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  board.dispatchEvent(new WheelEvent("wheel", {
    bubbles: true, cancelable: true, deltaY: 220,
    clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
  }));
})()`);
await sleep(700);
const afterPan = await evaluate("window.yanshi.state()");
console.log(
  `  ①b 放大后滚轮：userZoom ${viewportBeforePan.userZoom} → ${afterPan.userZoom}` +
    `（displayScale ${viewportBeforePan.zoom} → ${afterPan.zoom} —— 后者会被布局重排带动 ✗）`,
);
if (afterPan.userZoom !== viewportBeforePan.userZoom) {
  console.error("❌ 放大之后滚轮又改了**用户缩放** ✗");
  process.exit(1);
}
const shotPan = await capture("wheel-noop-zoomed");

const beforeLayer = await evaluate("window.yanshi.state().layerId");
const rowsBefore = await evaluate("document.querySelectorAll('.layer-row').length");
await evaluate("document.getElementById('layerAdd').click()");
await waitFor(`document.querySelectorAll('.layer-row').length > ${rowsBefore}`, "图层行增加", 8000);
const logTail = await evaluate(`(() => {
  const lines = Array.from(document.querySelectorAll("#log .line, #log div"));
  return lines.slice(-2).map((line) => line.textContent).join(" | ").slice(0, 160);
})()`);
console.log(`  ③ 面板行数 ${rowsBefore} ⇒ ${await evaluate("document.querySelectorAll('.layer-row').length")}｜日志：${logTail}`);
const layerState = await evaluate(`(() => {
  const rows = Array.from(document.querySelectorAll(".layer-row"));
  const selected = rows.find((row) => row.classList.contains("selected"));
  return {
    current: window.yanshi.state().layerId,
    selected: selected ? selected.dataset.layerId || null : null,
    rows: rows.length,
  };
})()`);
console.log(
  `  ③ 新建图层：之前 ${beforeLayer} ⇒ 现在 state=${layerState.current}、` +
    `面板高亮=${layerState.selected}（共 ${layerState.rows} 行）`,
);
if (!layerState.current || layerState.current === beforeLayer) {
  console.error("❌ 新建之后没有切到新图层（state 没变）");
  process.exit(1);
}
if (layerState.selected !== layerState.current) {
  console.error("❌ 面板高亮与当前图层不一致 ⇒ 用户会以为「在新层上画」，其实画在旧层 ✗");
  await capture("layer-selection-failed");
  process.exit(1);
}
const shotLayer = await capture("new-layer-selected");

const beforeStroke = await evaluate("window.yanshi.state()");
await evaluate(`(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, point) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 41, pointerType: "mouse",
    isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  fire("pointerdown", at(0.3, 0.45));
  await new Promise((r) => setTimeout(r, 60));
  for (const fx of [0.4, 0.5, 0.6]) { fire("pointermove", at(fx, 0.45)); await new Promise((r) => setTimeout(r, 60)); }
  fire("pointerup", at(0.6, 0.45));
})()`);
await sleep(2500); // 落笔 + 提交 + 预览（**这段正是原来抖动的窗口** ✓）
const afterStroke = await evaluate("window.yanshi.state()");
console.log(
  `  ⑤ 画一笔后：userZoom ${beforeStroke.userZoom} → ${afterStroke.userZoom}` +
    `（displayScale ${beforeStroke.zoom} → ${afterStroke.zoom} —— 仅诊断 ✓）`,
);
if (afterStroke.userZoom !== beforeStroke.userZoom) {
  console.error("❌ 画一笔把用户缩放改掉了 ⇒ 那就是「每笔抖一下」的根 ✗");
  await capture("stroke-zoom-reset-failed");
  process.exit(1);
}
const shotStroke = await capture("stroke-keeps-zoom");

// ④ 控制台
const errors = consoleLines.filter(
  (line) => /error|uncaught|exception|failed/i.test(line) && !/favicon/i.test(line),
);
console.log(`  ④ 控制台错误：${errors.length}`);
if (errors.length > 0) {
  errors.slice(0, 6).forEach((line) => console.error("     " + line.slice(0, 160)));
  process.exit(1);
}
console.log(
  JSON.stringify(
    {
      ok: true,
      wheel: { before: beforeWheel, after: afterWheel, panned, screenshot: shotWheel },
      wheelPan: { moved: panned, screenshot: shotPan },
      zoomInput: { displayScale: afterInput },
      layer: { before: beforeLayer, ...layerState, screenshot: shotLayer },
      strokeKeepsZoom: {
        before: beforeStroke.userZoom,
        after: afterStroke.userZoom,
        beforeScale: beforeStroke.zoom,
        afterScale: afterStroke.zoom,
        screenshot: shotStroke,
      },
      consoleErrors: errors.length,
    },
    null,
    2,
  ),
);
ws.close();
