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
//
//
// 用法：node scripts/browser-stroke-refresh.mjs "http://127.0.0.1:<port>/?doc=<id>&token=<token>"
const url = process.argv[2];
const debugPort = process.env.CDP_PORT || "9333";
const shotsDir = process.env.SHOT_DIR || "/tmp/yanshi-stroke-refresh";
if (!url) {
  console.error("用法: node scripts/browser-stroke-refresh.mjs <viewer-url>");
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
const inkOnCanvas = () =>
  evaluate(`(() => {
    const board = document.getElementById("board");
    const ctx = board.getContext("2d");
    const data = ctx.getImageData(0, 0, board.width, board.height).data;
    let ink = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 32 && !(data[i] > 245 && data[i + 1] > 245 && data[i + 2] > 245)) ink += 1;
    }
    return { ink, w: board.width, h: board.height };
  })()`);
const dragStroke = (pointerId, fx0, fy0, fx1, fy1) =>
  evaluate(`(async () => {
    const board = document.getElementById("board");
    const rect = board.getBoundingClientRect();
    const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
    const fire = (type, point) => board.dispatchEvent(new PointerEvent(type, {
      bubbles: true, cancelable: true, pointerId: ${pointerId}, pointerType: "mouse",
      isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
    }));
    fire("pointerdown", at(${fx0}, ${fy0}));
    await new Promise((r) => setTimeout(r, 40));
    for (let step = 1; step <= 6; step += 1) {
      const t = step / 6;
      fire("pointermove", at(${fx0} + (${fx1} - ${fx0}) * t, ${fy0} + (${fy1} - ${fy0}) * t));
      await new Promise((r) => setTimeout(r, 40));
    }
    fire("pointerup", at(${fx1}, ${fy1}));
  })()`);

await send("Runtime.enable");
await send("Page.enable");
await send("Page.navigate", { url });
await send("Page.reload", { ignoreCache: true });
if (!(await waitFor("typeof window.yanshi === 'object' && !!document.getElementById('board')", "查看器就绪"))) {
  process.exit(3);
}
await waitFor("window.yanshi.state().serverBlits > 0 || !!window.yanshi.state().needsServerPixels", "首帧", 15000);

const beforeLayer = await evaluate("window.yanshi.state().layerId");
const before = await inkOnCanvas();
const blitsBefore = await evaluate("window.yanshi.state().serverBlits");
await evaluate("document.getElementById('layerAdd').click()");
await waitFor(
  `window.yanshi.state().layerId !== ${JSON.stringify(beforeLayer)}`,
  "切到新图层",
  8000,
);
const afterLayer = await evaluate("window.yanshi.state().layerId");
const inkAfterLayer = await inkOnCanvas();
await dragStroke(51, 0.3, 0.5, 0.62, 0.5);
await waitFor(
  `window.yanshi.state().serverBlits > ${blitsBefore}`,
  "落笔之后的补画",
  10000,
);
await sleep(1200);
const after = await inkOnCanvas();
const state = await evaluate("window.yanshi.state()");
console.log(
  `  图层：${beforeLayer} ⇒ ${afterLayer}｜画布墨：落笔前 ${before.ink} ⇒ 新建图层后 ${inkAfterLayer.ink} ⇒ 落笔后 ${after.ink}`,
);
console.log(
  `  补画：次数 ${blitsBefore} ⇒ ${state.serverBlits}｜最后一次面积 ${state.lastServerBlitArea}` +
    `（整视口 ${after.w * after.h}）｜needsServerPixels=${state.needsServerPixels}`,
);
console.log("  补画流水：" + JSON.stringify(state.blitLog));
if (after.ink <= Math.max(before.ink, inkAfterLayer.ink) + 50) {
  console.error(
    "❌ 落笔之后画布上没有出现新墨 ⇒「只有手工刷新才看得见」那条没修好 ✗",
  );
  await capture("stroke-refresh-failed");
  process.exit(1);
}
const samples = [];
for (let i = 0; i < 9; i += 1) {
  samples.push((await inkOnCanvas()).ink);
  await sleep(120);
}
const low = Math.min(...samples);
console.log(
  `  ② 落笔后墨量采样：${samples.join(" → ")}（最低 ${low}，落笔时 ${after.ink}）` +
    `｜跳过空白覆盖 ${state.blankBlitsSkipped} 次｜服务端最后一次给的墨 ${state.lastBlitServerInk}`,
);
if (low < after.ink * 0.9) {
  console.error(
    `❌ 落笔之后画布墨量掉过（最低 ${low} < 落笔时 ${after.ink} 的 90%）` +
      " ⇒ 那就是人眼能察觉的那一下闪/抖 ✗",
  );
  await capture("stroke-flash-failed");
  process.exit(1);
}
const shot = await capture("stroke-stable-after-commit");
const errors = consoleLines.filter(
  (line) => /error|uncaught|exception|failed/i.test(line) && !/favicon/i.test(line),
);
console.log(`  ③ 控制台错误：${errors.length}`);
if (errors.length > 0) {
  errors.slice(0, 4).forEach((line) => console.error("     " + line.slice(0, 160)));
  process.exit(1);
}
console.log(
  JSON.stringify(
    {
      ok: true,
      layer: { before: beforeLayer, after: afterLayer },
      ink: { before: before.ink, afterLayer: inkAfterLayer.ink, after: after.ink },
      blits: { before: blitsBefore, after: state.serverBlits, lastArea: state.lastServerBlitArea },
      canvas: { w: after.w, h: after.h },
      inkSamples: samples,
      blankBlitsSkipped: state.blankBlitsSkipped,
      screenshot: shot,
    },
    null,
    2,
  ),
);
ws.close();
