#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
//
//
const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const port = process.env.CDP_PORT || "9333";
if (!url) { console.error("用法: node scripts/browser-offline-reload.mjs <viewer-url> [cdpPort]"); process.exit(2); }
const SAMPLER = `(() => {
  const nodes = Array.from(document.querySelectorAll("img, canvas")).filter((node) => {
    const box = node.getBoundingClientRect();
    return box.width >= 64 && box.height >= 64;
  });
  if (nodes.length === 0) return { error: "页面上没有够大的 img/canvas" };
  const byId = nodes.find((node) => node.id === "board");
  const canvas = byId || nodes.reduce((best, node) => {
    const box = node.getBoundingClientRect();
    const area = box.width * box.height;
    return area > best.area ? { node, area } : best;
  }, { node: nodes[0], area: 0 }).node;
  const off = document.createElement("canvas");
  off.width = canvas.width; off.height = canvas.height;
  const ctx = off.getContext("2d");
  if (!ctx) return { error: "拿不到 2D 上下文" };
  try { ctx.drawImage(canvas, 0, 0); } catch (error) { return { error: "drawImage 失败：" + error }; }
  let data;
  try { data = ctx.getImageData(0, 0, off.width, off.height).data; } catch (error) { return { error: "getImageData 失败：" + error }; }
  let dark = 0, ink = 0, total = 0;
  for (let i = 0; i < data.length; i += 4) {
    total += 1;
    const [r, g, b, a] = [data[i], data[i + 1], data[i + 2], data[i + 3]];
    if (a > 32 && !(r > 245 && g > 245 && b > 245)) ink += 1;
    if (a > 32 && r < 140 && g < 140 && b < 140) dark += 1;
  }
  return { dark, ink, total, width: off.width, height: off.height };
})()`;

async function waitForInk(label, limit = 80, step = 250) {
  let last = null;
  for (let i = 0; i < limit; i += 1) {
    last = await evaluate(SAMPLER);
    if (last && !last.error && last.dark > 50) {
      console.log(`  · ${label}：第 ${i + 1} 次采样出墨（dark=${last.dark}，${last.width}x${last.height}）`);
      return last;
    }
    await sleep(step);
  }
  console.log(`  · ${label}：轮询 ${limit} 次仍无墨（最后一次 ${JSON.stringify(last)}）`);
  return last;
}
const diagnose = () => evaluate(`(async () => {
    const s = window.yanshiStats || {};
    const out = { repair: s.docAtomRepair ?? null, kernelHead: s.kernelHead ?? null,
                  wasm: !!s.wasm, blits: (s.blitLog || []).slice(-4).map((b) => b.reason),
                  docId: (window.yanshi && window.yanshi.state) ? window.yanshi.state().docId : null };
    try {
      const log = await window.yanshiCallTool("get_log", {});
      out.atoms = (log.atoms || []).map((a) => a.kind);
    } catch (e) { out.atoms = "throw:" + String((e && e.message) || e).slice(0, 80); }
    out.pageLog = (document.getElementById("log") || {}).innerText ? document.getElementById("log").innerText.slice(0, 180) : "";
    return out;
  })()`);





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
await send("Runtime.enable"); await send("Page.enable"); await send("Network.enable");
const reload = async (offline) => {
  await send("Network.emulateNetworkConditions", { offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  await send("Page.navigate", { url });
  for (let i = 0; i < 40; i++) {
    await sleep(300);
    try { if (await evaluate('document.readyState === "complete" && !!document.getElementById("board")')) { await sleep(800); break; } } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
  }
  return await waitForInk("采样");
};

const blank = await reload(false);
console.log("  正对照（未落笔）：" + JSON.stringify(blank));
const failures = [];
if (!blank || blank.error) { console.log("  ✗ 取样器不可用 ⇒ 判据自身前提不成立（不是产品问题）⇒ " + JSON.stringify(blank)); socket.close(); process.exit(3); }
if (blank.dark > 50) failures.push(`未落笔的画布上就有 ${blank.dark} 个深色像素 ⇒ 量法不可信 ✗`);

const PAINT = `(async () => {
  const board = document.getElementById("board");
  if (!board) return "no-board";
  const rect = board.getBoundingClientRect();
  if (rect.width < 32 || rect.height < 32) return "board-too-small:" + Math.round(rect.width) + "x" + Math.round(rect.height);
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, fx, fy) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 71, pointerType: "mouse", isPrimary: true,
    buttons: type === "pointerup" ? 0 : 1, ...at(fx, fy),
  }));
  const color = document.getElementById("color");
  if (color) color.value = "#101010";
  const brush = document.querySelector('button[data-tool="brush"]');
  if (brush) brush.click();
  const size = document.getElementById("size");
  if (size) size.value = "24";
  await new Promise((r) => setTimeout(r, 250));
  fire("pointerdown", 0.30, 0.50);
  for (let i = 1; i <= 8; i += 1) {
    fire("pointermove", 0.30 + 0.05 * i, 0.50);
    await new Promise((r) => setTimeout(r, 30));
  }
  fire("pointerup", 0.70, 0.50);
  return "dispatched";
})()`;
for (let i = 0; i < 80; i += 1) {
  if (await evaluate("!!(window.yanshi && window.yanshi.kernelStats && window.yanshi.kernelStats())")) break;
  await sleep(250);
}
const atomsBefore = await evaluate(`(async () => {
  try { const l = await window.yanshiCallTool("get_log", {}); return (l.atoms || []).length; }
  catch (e) { return -1; }
})()`);
const painted = await evaluate(PAINT);
console.log("  · 落笔 = " + JSON.stringify(painted));
if (painted !== "dispatched") {
  console.log("  ⊘ 不可判：页面里没法落笔（" + JSON.stringify(painted) + "）⇒ 不是产品结论");
  socket.close();
  process.exit(3);
}

const drawn = await waitForInk("落笔后");
if (!drawn || drawn.error || drawn.dark <= 50) {
  failures.push(`在页面里落笔之后画布上没有墨（${JSON.stringify(drawn)}）⇒ 静态 PWA 的本地落笔没有生效 ✗｜诊断 ${JSON.stringify(await diagnose())}`);
}

if (atomsBefore >= 0) {
  let committed = null;
  for (let i = 0; i < 40; i += 1) {
    committed = await evaluate(`(async () => {
      try { const l = await window.yanshiCallTool("get_log", {}); return (l.atoms || []).length; }
      catch (e) { return -1; }
    })()`);
    if (committed > atomsBefore) break;
    await sleep(250);
  }
  console.log(`  · 提交：落笔前 ${atomsBefore} 条 ⇒ 现在 ${committed} 条`);
  if (!(committed > atomsBefore)) {
    failures.push(`落笔 10 秒内没有进日志（落笔前 ${atomsBefore} 条、现在 ${committed} 条）⇒ 只有乐观上屏、没有提交 ✗`);
  }
}

const online = await reload(false);
console.log("  在线（已落笔）：" + JSON.stringify(online));
if (!online || online.error) failures.push("在线时取样失败 ⇒ 判据无效 ✗");
else if (online.dark <= 50) failures.push(`在线时画布上只有 ${online.dark} 个深色像素 ⇒ 那一笔没渲染出来 ✗｜诊断 ${JSON.stringify(await diagnose())}`);

const offline = await reload(true);
const NEGATIVE_CONTROL = "/api/__offline_negative_control__?nonce=" + Date.now();
const controlProbe = await evaluate(`(() => new Promise((resolve) => {
  const xhr = new XMLHttpRequest();
  xhr.open("GET", ${JSON.stringify(NEGATIVE_CONTROL)}, true);
  xhr.onload = () => resolve({ failed: false, status: xhr.status, bytes: -1, onLine: navigator.onLine, via: "xhr" });
  xhr.onerror = () => resolve({ failed: true, status: xhr.status, onLine: navigator.onLine, via: "xhr" });
  xhr.send();
}))()`);
console.log("  · 负对照（未缓存接口必须失败；XHR 绕开 api-local 对 window.fetch 的接管）= " + JSON.stringify(controlProbe));
console.log("  断网重载后：" + JSON.stringify(offline));
if (!offline || offline.error) failures.push("断网重载后取样失败（页面可能根本没打开）✗");
else if (offline.dark <= 50) failures.push(`断网重载后画布上只有 ${offline.dark} 个深色像素 ⇒ 像素没有落到浏览器本地存储 ✗（目标：≥ 在线时的九成）｜诊断 ${JSON.stringify(await diagnose())}`);
else if (online && offline.dark < online.dark * 0.9) failures.push(`断网重载后墨量 ${offline.dark} 明显少于在线时的 ${online.dark} ⇒ 本地读回不完整 ✗`);
if (!(controlProbe && controlProbe.failed)) {
  failures.push(`负对照失败：断网后未缓存的 ${NEGATIVE_CONTROL} 仍然成功（${JSON.stringify(controlProbe)}）⇒ 断网模拟没有生效 ⇒ 判据作废（VOID）`);
}

if (failures.length) { console.log("  ✗ " + failures.join("；")); socket.close(); process.exit(1); }
console.log("  ✓ 离线重载：那一笔仍在（像素来自浏览器本地存储）");
socket.close();
process.exit(0);
