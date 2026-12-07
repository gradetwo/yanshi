#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
// `commitShape` 里那条"画笔不能走本地内核"的说明 ✓）⇒ 断网时 `brush_stroke` 只进离线队列 ✓、
//
//
// 用法：node scripts/browser-offline-brush.mjs <viewer-url> <base> <token> [cdpPort]
const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const base = process.argv[3];
// **★★★ 重新导航时也必须带 `render=client` ✗ ★★★**（**第 782 轮修；**CI 实测 ✓）
//     ＋ **∴ 而**那**丢掉了 `render=client`**✗（**∴ 它**只在上文的 `url`（`YANSHI_VIEWER_URL`）里 ✓）
//     ＋ **∴ 所以**：**重新导航也要**显式带上 `render=client`** ✓ ★
const VIEWER_RENDER = "render=client&lang=zh";

const token = process.argv[4];
const port = process.env.CDP_PORT || process.argv[5] || "9333";
if (!url || !base) {
  console.error("用法: node scripts/browser-offline-brush.mjs <viewer-url> <base> <token> [cdpPort]");
  process.exit(2);
}
const BRUSH = "100%_Opaque";
const SIZE = 20;
const COLOUR = "#101820";
const STROKE = [[80, 70], [110, 95], [140, 80], [170, 110], [200, 95]];


let targets;

try {

  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();

} catch (error) {

  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");

  process.exit(3);

}
const page = targets.find((target) => target.type === "page");
if (!page) { console.error("没有页面目标 ⇒ 判据自身前提不成立（不是产品问题，也不是通过）"); process.exit(3); }
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();
let brushStrokeRequests = 0;
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.method === "Network.requestWillBeSent") {
    const request = (message.params && message.params.request) || {};
    if (String(request.url || "").includes("/api/tools/brush_stroke")) brushStrokeRequests += 1;
  }
  if (message.id && pending.has(message.id)) { pending.get(message.id)(message); pending.delete(message.id); }
};
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) => new Promise((resolve) => {
  const id = nextId++;
  pending.set(id, resolve);
  socket.send(JSON.stringify({ id, method, params: params || {} }));
});
const evaluate = async (expression) => {
  const result = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (result.result && result.result.exceptionDetails) {
    return { __error: String((result.result.exceptionDetails.exception || {}).description ||
      JSON.stringify(result.result.exceptionDetails)).slice(0, 300) };
  }
  return result.result?.result?.value;
};
const connectTarget = async (target) => {
  const targetSocket = new WebSocket(target.webSocketDebuggerUrl);
  let targetNextId = 1;
  const targetPending = new Map();
  targetSocket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    if (message.id && targetPending.has(message.id)) {
      targetPending.get(message.id)(message);
      targetPending.delete(message.id);
    }
  };
  await new Promise((open) => { targetSocket.onopen = open; });
  const targetSend = (method, params) =>
    new Promise((resolve) => {
      const id = targetNextId++;
      targetPending.set(id, resolve);
      targetSocket.send(JSON.stringify({ id, method, params: params || {} }));
    });
  const targetEvaluate = async (expression) => {
    const needsAwait = /\basync\b/.test(expression);
    const message = await targetSend("Runtime.evaluate", {
      expression,
      returnByValue: true,
      ...(needsAwait ? { awaitPromise: true } : {}),
    });
    const result = message.result || {};
    return result.result ? result.result.value : undefined;
  };
  return { socket: targetSocket, send: targetSend, evaluate: targetEvaluate };
};
await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Network.setCacheDisabled", { cacheDisabled: true });

const failures = [];
const waitComplete = async () => {
  for (let i = 0; i < 60; i += 1) {
    await sleep(300);
    try { if (await evaluate('document.readyState === "complete" && !!document.getElementById("board")')) break; } catch (_) { /* 还没就绪 */ }
  }
  await sleep(1000);
};
const BOARD_B64 = `(() => {
  const canvas = document.getElementById("board");
  const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < data.length; i += chunk) {
    binary += String.fromCharCode.apply(null, data.subarray(i, i + chunk));
  }
  return btoa(binary);
})()`;
const INK = `(() => {
  const canvas = document.getElementById("board");
  const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
  let nonBackground = 0;
  let dark = 0;
  for (let i = 0; i < data.length; i += 4) {
    if (data[i + 3] > 8) {
      if (!(data[i] === 255 && data[i + 1] === 255 && data[i + 2] === 255)) nonBackground += 1;
      if (data[i] + data[i + 1] + data[i + 2] < 240) dark += 1;
    }
  }
  return { nonBackground, dark };
})()`;
/// **有界等出墨** ✓（等待条件与断言条件对齐 ✓ —— 第 1116 轮定的规矩 ✓）。
const waitForInk = async (label, limit) => {
  let last = null;
  let stable = 0;
  for (let i = 0; i < limit; i += 1) {
    await sleep(250);
    last = await evaluate(INK);
    if (last && last.nonBackground > 0) {
      stable += 1;
      if (stable >= 2) { console.log(`  · ${label}：第 ${i + 1} 次采样连续出墨（非背景 ${last.nonBackground}）`); return last; }
    } else {
      stable = 0;
    }
  }
  console.log(`  · ${label}：轮询 ${limit} 次仍没有稳定出墨（最后一次 ${JSON.stringify(last)}）`);
  return last;
};
const selectBrush = async () => {
  let last = null;
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await evaluate(`(() => { const button = document.getElementById("brushLibraryOpen"); if (button) button.click(); return true; })()`);
    await sleep(400);
    last = await evaluate(`(() => {
      const select = document.getElementById("brush");
      if (!select) return { found: false, reason: "no-select" };
      const option = [...select.options].find((item) => item.value === ${JSON.stringify(BRUSH)});
      if (!option) return { found: false, reason: "no-option", options: select.options.length,
        sample: [...select.options].slice(0, 4).map((item) => item.value) };
      select.value = option.value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
      return { found: true, value: option.value, options: select.options.length };
    })()`);
    if (last && last.found) break;
  }
  await sleep(300);
  return last;
};
const PAINT = `(async () => {
  const canvas = document.getElementById("board");
  const rect = canvas.getBoundingClientRect();
  const scaleX = canvas.width / rect.width;
  const scaleY = canvas.height / rect.height;
  const event = (x, y, extra) => Object.assign({
    bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", isPrimary: true,
    button: 0, buttons: 1, clientX: rect.left + x / scaleX, clientY: rect.top + y / scaleY,
  }, extra || {});
  const points = ${JSON.stringify(STROKE)};
  canvas.dispatchEvent(new PointerEvent("pointerdown", event(points[0][0], points[0][1])));
  await new Promise((resolve) => setTimeout(resolve, 30));
  for (let index = 1; index < points.length; index += 1) {
    for (let step = 1; step <= 4; step += 1) {
      const t = step / 4;
      const x = points[index - 1][0] + (points[index][0] - points[index - 1][0]) * t;
      const y = points[index - 1][1] + (points[index][1] - points[index - 1][1]) * t;
      canvas.dispatchEvent(new PointerEvent("pointermove", event(x, y)));
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  }
  canvas.dispatchEvent(new PointerEvent("pointerup",
    event(points[points.length - 1][0], points[points.length - 1][1], { buttons: 0 })));
  return "dispatched";
})()`;
const preparePage = async (docId, docToken) => {
  await send("Page.navigate", { url: `${base}/?doc=${docId}&token=${docToken}&${VIEWER_RENDER}` });
  await waitComplete();
  const chosen = await selectBrush();
  await evaluate(`(() => { window.yanshi.setColor(${JSON.stringify(COLOUR)}); window.yanshi.setSize(${SIZE}); return true; })()`);
  await sleep(200);
  let kernel = null;
  for (let i = 0; i < 40; i += 1) {
    kernel = await evaluate("window.yanshi.kernelStats()");
    if (kernel) break;
    await sleep(250);
  }
  if (!kernel) console.log(`  · 注意：${docId} 的内核仍未就绪（kernelStats() = null）`);
  return chosen;
};

//
// `browser-render-switch` 报「内核句柄 = false」✗ —— 两条都不是它们自己的问题 ✓。
await send("Page.navigate", { url });
await waitComplete();
const swState = await evaluate(`(async () => {
  if (!("serviceWorker" in navigator)) return "no-api";
  try {
    const registration = await Promise.race([
      navigator.serviceWorker.ready,
      new Promise((resolve) => setTimeout(resolve, 12000)),
    ]);
    return registration ? (registration.active ? "active" : "installed") : "timeout";
  } catch (error) { return "error:" + error; }
})()`);
console.log(`  · Service Worker = ${swState}`);
if (swState !== "active") failures.push(`Service Worker 未激活（${swState}）⇒ 离线那一段无法成立`);

const suffix = Date.now().toString(36);
const onlineDoc = { id: `crit_obrush_on_${suffix}` };
const offlineDoc = { id: `crit_obrush_off_${suffix}` };
for (const doc of [onlineDoc, offlineDoc]) {
  const created = await fetch(`${base}/api/documents`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc.id, width: 320, height: 240 }),
  }).then((response) => response.json()).catch((error) => ({ error: String(error) }));
  if (!created || !created.token) {
    console.log(`  ✗ 无法新建对照文档 ${doc.id} ⇒ 判据无效：${JSON.stringify(created).slice(0, 160)}`);
    socket.close();
    process.exit(1);
  }
  doc.token = created.token;
}
for (const doc of [onlineDoc, offlineDoc]) {
  await send("Page.navigate", { url: `${base}/?doc=${doc.id}&token=${doc.token}&${VIEWER_RENDER}` });
  await waitComplete();
  for (let i = 0; i < 40; i += 1) {
    if (await evaluate("window.yanshi.kernelStats()")) break;
    await sleep(250);
  }
}

// ③ 在线那一笔
const onlineBrush = await preparePage(onlineDoc.id, onlineDoc.token);
console.log(`  · 在线选笔 = ${JSON.stringify(onlineBrush)}`);
if (!onlineBrush || !onlineBrush.found) failures.push(`在线选不到笔刷 ${BRUSH} ⇒ 判据无效（${JSON.stringify(onlineBrush)}）`);
const onlineBefore = await evaluate(INK);
console.log(`  · 在线落笔前：${JSON.stringify(onlineBefore)}`);
console.log(`  · 在线落笔 = ${await evaluate(PAINT)}`);
let onlineStats = null;
for (let i = 0; i < 40; i += 1) {
  await sleep(250);
  onlineStats = await evaluate(`(() => {
    const stats = window.yanshiStats;
    return { serverBlits: stats.serverBlits || 0, serverInk: stats.lastBlitServerInk || 0,
             kernelHead: stats.kernelHead || 0, kernel: window.yanshi.kernelStats() };
  })()`);
  if (onlineStats && onlineStats.serverBlits > 0 && onlineStats.serverInk > 0) break;
}
const onlineInk = await waitForInk("在线", 24);
const onlineBoard = await evaluate(BOARD_B64);
const onlineSize = await evaluate(`(() => { const c = document.getElementById("board"); return { w: c.width, h: c.height }; })()`);
console.log(`  · 在线落笔后：${JSON.stringify(onlineInk)}｜补画 ${onlineStats && onlineStats.serverBlits} 次｜服务端墨 ${onlineStats && onlineStats.serverInk}`);
if (!onlineInk || onlineInk.nonBackground <= 0) failures.push(`在线落笔后画布上没有墨 ⇒ 判据前提不成立（${JSON.stringify(onlineInk)}）`);

// ④ 断网 + 在**另一份同样全新的文档**上画同一笔
await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
const swTarget = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json())
  .find((target) => target.type === "service_worker");
const swControl = swTarget ? await connectTarget(swTarget) : null;
if (swControl) await swControl.send("Runtime.enable");
const setServiceWorkerFetch = async (broken) => {
  if (!swControl) return false;
  const value = await swControl.evaluate(
    broken
      ? `(() => { if (!self.__yanshiRealFetch) self.__yanshiRealFetch = self.fetch;
           self.fetch = () => Promise.reject(new TypeError("yanshi-offline-stub")); return typeof self.fetch; })()`
      : `(() => { if (self.__yanshiRealFetch) self.fetch = self.__yanshiRealFetch; return typeof self.fetch; })()`,
  );
  return value === "function";
};
if (!(await setServiceWorkerFetch(true))) {
  console.error("  ✗ 切不断 service worker 的网络（拿不到 SW 调试目标 / 桩没装上）⇒ 判据无法作出离线结论");
  if (swControl) swControl.socket.close();
  socket.close();
  process.exit(1);
}
const NEGATIVE_CONTROL = "/api/__offline_negative_control__?nonce=" + Date.now();
const controlProbe = swControl
  ? await swControl.evaluate(`(async () => {
      const isStub = self.fetch !== self.__yanshiRealFetch;
      if (!isStub) return { failed: false, why: "sw-fetch-is-not-stubbed" };
      try {
        await self.fetch("${NEGATIVE_CONTROL}");
        return { failed: false, why: "stub-did-not-reject" };
      } catch (error) {
        return { failed: true, error: String(error) };
      }
    })()`)
  : { failed: false, why: "no-sw-control-target" };
console.log("  · 负对照（SW 桩必须让未缓存请求失败）= " + JSON.stringify(controlProbe));
if (!(controlProbe && controlProbe.failed)) {
  console.error(`  ⊘ 判据作废（VOID）：断网后未缓存的 ${NEGATIVE_CONTROL} 仍然成功（${JSON.stringify(controlProbe)}）⇒ 断网模拟没有生效 ⇒ 本跑没有结论`);
  await setServiceWorkerFetch(false);
  if (swControl) swControl.socket.close();
  await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  socket.close();
  process.exit(1);
}
brushStrokeRequests = 0; // **只数离线之后的** ✓
const offlineBrush = await preparePage(offlineDoc.id, offlineDoc.token);
const onlineFlag = await evaluate("navigator.onLine");
console.log(`  · 离线 onLine=${onlineFlag}｜选笔 = ${JSON.stringify(offlineBrush)}`);
if (!offlineBrush || !offlineBrush.found) failures.push(`离线选不到笔刷 ${BRUSH} ⇒ 用户离线根本没法用这支笔（${JSON.stringify(offlineBrush)}）`);
const offlineBefore = await evaluate(INK);
let kernelBefore = await evaluate("window.yanshi.kernelStats()");
for (let i = 0; i < 40 && !kernelBefore; i += 1) {
  await sleep(250);
  kernelBefore = await evaluate("window.yanshi.kernelStats()");
}
if (!kernelBefore) failures.push("离线时内核没有就绪（kernelStats() 为 null）⇒ 本地根本画不了");
console.log(`  · 离线落笔前：${JSON.stringify(offlineBefore)}｜内核 ${JSON.stringify(kernelBefore)}`);
console.log(`  · 离线落笔 = ${await evaluate(PAINT)}`);
let offlineStats = null;
for (let i = 0; i < 60; i += 1) {
  await sleep(250);
  offlineStats = await evaluate(`(() => {
    const stats = window.yanshiStats;
    const kernelInk = (() => {
      const kernel = state.kernel;
      if (!kernel || typeof kernel.render_region_rgba !== "function") return -1;
      const rgba = kernel.render_region_rgba(0, 0, 320, 240);
      let ink = 0;
      for (let i = 0; i + 3 < rgba.length; i += 4) {
        if (rgba[i + 3] > 8 && !(rgba[i] === 255 && rgba[i + 1] === 255 && rgba[i + 2] === 255)) ink += 1;
      }
      return ink;
    })();
    return { serverBlits: stats.serverBlits || 0, offlineBrushPaints: stats.offlineBrushPaints || 0,
             kernelInk: kernelInk,
             kernelHead: stats.kernelHead || 0, outbox: window.yanshi.outbox() };
  })()`);
  if (offlineStats && offlineStats.offlineBrushPaints > 0) break;
}
const offlineInk = await waitForInk("离线", 24);
const kernelAfter = await evaluate("window.yanshi.kernelStats()");
const offlineBoard = await evaluate(BOARD_B64);
const offlineSize = await evaluate(`(() => { const c = document.getElementById("board"); return { w: c.width, h: c.height }; })()`);
const outbox = await evaluate("window.yanshi.outbox()");
console.log(`  · 离线落笔后：${JSON.stringify(offlineInk)}｜内核 ${JSON.stringify(kernelAfter)}`);
console.log(`  · 离线本地落笔次数 = ${offlineStats && offlineStats.offlineBrushPaints}｜内核渲染墨 = ${offlineStats && offlineStats.kernelInk}｜离线期间 brush_stroke 请求数 = ${brushStrokeRequests}｜离线队列 = ${JSON.stringify(outbox && { pending: outbox.pending, state: outbox.state })}`);

await send("Page.reload", { ignoreCache: false });
await waitComplete();
let reloadKernel = await evaluate("window.yanshi.kernelStats()");
for (let i = 0; i < 60 && !reloadKernel; i += 1) {
  await sleep(250);
  reloadKernel = await evaluate("window.yanshi.kernelStats()");
}
const reloadInk = await waitForInk("断网重载后", 40);
const reloadBoard = await evaluate(BOARD_B64);
const reloadReplayed = await evaluate("window.yanshiStats.offlineBrushReplayed || 0");
const reloadOutbox = await evaluate("window.yanshi.outbox()");
console.log(`  · 断网重载后：${JSON.stringify(reloadInk)}｜内核 ${JSON.stringify(reloadKernel && { head_seq: reloadKernel.head_seq, blobs: reloadKernel.blobs })}｜本地重放 ${reloadReplayed} 笔｜队列 ${JSON.stringify({ pending: reloadOutbox && reloadOutbox.pending })}`);

// ⑤ 三条断言
if (!offlineInk || offlineInk.nonBackground <= offlineBefore.nonBackground) {
  failures.push(`离线画不出墨：非背景像素 ${offlineBefore && offlineBefore.nonBackground} => ${offlineInk && offlineInk.nonBackground}`);
}
const blobsBefore = (kernelBefore && kernelBefore.blobs) || 0;
const blobsAfter = (kernelAfter && kernelAfter.blobs) || 0;
const headAfter = (kernelAfter && kernelAfter.head_seq) || 0;
if (!(offlineStats && offlineStats.offlineBrushPaints >= 1)) {
  failures.push("离线落笔没有走本地内核那条路（offlineBrushPaints 没涨）⇒ 墨不是内核给的");
}
if (!(offlineStats && offlineStats.kernelInk > 0)) {
  failures.push(`内核自己渲染出来的画布里没有这一笔（kernelInk=${offlineStats && offlineStats.kernelInk}）` +
    "⇒ 画布上的墨不是内核落笔的结果（很可能是拖动期预览的残留）");
}
if (!(blobsAfter > blobsBefore)) {
  failures.push(`内核 CAS 里没有新增笔触位图（blobs ${blobsBefore} => ${blobsAfter}）⇒ 内核没有真的画`);
}
if (!(headAfter >= 2 && offlineStats && offlineStats.kernelHead >= 2)) {
  failures.push(`内核日志 HEAD 没有增长（kernel.stats.head_seq=${headAfter}，页面 kernelHead=${offlineStats && offlineStats.kernelHead}）`);
}
if (brushStrokeRequests !== 0) {
  failures.push(`离线期间仍然把 brush_stroke 发了出去（${brushStrokeRequests} 次）⇒ 出现服务端往返`);
}
if (onlineFlag !== false) {
  failures.push(`网络并没有真的被切断（navigator.onLine=${onlineFlag}）⇒ 判据前提不成立`);
}
if (!(controlProbe && controlProbe.failed)) {
  failures.push(`负对照失败：断网后未缓存的 ${NEGATIVE_CONTROL} 仍然成功（${JSON.stringify(controlProbe)}）⇒ 断网模拟没有生效 ⇒ 判据作废（VOID）`);
}
if (!(reloadInk && reloadInk.nonBackground > 0)) {
  failures.push(`断网重载后那一笔没了（非背景像素 ${reloadInk && reloadInk.nonBackground}）⇒ 离线落笔没有挺过刷新`);
}
if (!(reloadReplayed >= 1)) {
  failures.push(`断网重载后没有从离线队列重放（offlineBrushReplayed=${reloadReplayed}）⇒ 笔触没有本地持久来源`);
}
if (!(reloadKernel && reloadKernel.blobs >= 1)) {
  failures.push(`断网重载后的内核里没有那张位图（blobs=${reloadKernel && reloadKernel.blobs}）`);
}
if (!reloadBoard || typeof reloadBoard !== "string") {
  failures.push("断网重载后读画布失败 ⇒ 逐字节比对无法进行");
} else if (offlineBoard && typeof offlineBoard === "string" && reloadBoard !== offlineBoard) {
  const leftReload = Buffer.from(offlineBoard, "base64");
  const rightReload = Buffer.from(reloadBoard, "base64");
  let differingReload = 0;
  for (let index = 0; index < Math.min(leftReload.length, rightReload.length); index += 1) {
    if (leftReload[index] !== rightReload[index]) differingReload += 1;
  }
  failures.push(`断网重载后的画布与刷新前不同（${differingReload} 个字节不同）⇒ 重放不是同一笔`);
}
if (!offlineBoard || typeof offlineBoard !== "string" || !onlineBoard || typeof onlineBoard !== "string") {
  failures.push("读画布失败 ⇒ 逐字节比对无法进行");
} else {
  const left = Buffer.from(onlineBoard, "base64");
  const right = Buffer.from(offlineBoard, "base64");
  const sameWidth = onlineSize && offlineSize && onlineSize.w === offlineSize.w;
  const rows = sameWidth ? Math.min(onlineSize.h, offlineSize.h) : null;
  const length = rows === null ? Math.min(left.length, right.length) : Math.min(rows * onlineSize.w * 4, left.length, right.length);
  let differing = 0;
  let maxDelta = 0;
  let firstDiff = -1;
  for (let index = 0; index < length; index += 1) {
    const delta = Math.abs(left[index] - right[index]);
    if (delta !== 0) {
      differing += 1;
      if (firstDiff < 0) firstDiff = index;
      if (delta > maxDelta) maxDelta = delta;
    }
  }
  const layoutNote = rows === null
    ? `尺寸未知 ⇒ 只比前 ${length} 字节`
    : (onlineSize.h === offlineSize.h ? `同尺寸 ${onlineSize.w}×${onlineSize.h}` :
      `板高差 ${Math.abs(onlineSize.h - offlineSize.h)} 行（${onlineSize.w}×${onlineSize.h} vs ${offlineSize.w}×${offlineSize.h}）⇒ 只比重叠 ${onlineSize.w}×${rows}`);
  console.log(`  · 逐字节比对：${layoutNote}｜不同 ${differing}` +
    (firstDiff >= 0 ? `｜首个 @${firstDiff}（像素 ${(firstDiff / 4) | 0}，通道 ${firstDiff % 4}）｜最大通道差 ${maxDelta}` : "") +
    `｜${differing === 0 ? "**重叠区逐字节相同** ✓" : "有差异 ✗"}`);
  const bgAt = (buf, index) => buf[index] > 245 && buf[index + 1] > 245 && buf[index + 2] > 245;
  let inkLeft = 0; let inkRight = 0; let sumXL = 0; let sumYL = 0; let sumXR = 0; let sumYR = 0;
  for (let index = 0; index + 3 < length; index += 4) {
    const px = (index / 4) % onlineSize.w;
    const py = Math.floor((index / 4) / onlineSize.w);
    if (left[index + 3] > 8 && !bgAt(left, index)) { inkLeft += 1; sumXL += px; sumYL += py; }
    if (right[index + 3] > 8 && !bgAt(right, index)) { inkRight += 1; sumXR += px; sumYR += py; }
  }
  const ratio = differing / Math.max(1, length);
  const inkGap = Math.abs(inkRight - inkLeft) / Math.max(1, inkLeft);
  const cxL = inkLeft ? sumXL / inkLeft : 0; const cyL = inkLeft ? sumYL / inkLeft : 0;
  const cxR = inkRight ? sumXR / inkRight : 0; const cyR = inkRight ? sumYR / inkRight : 0;
  const shift = Math.hypot(cxR - cxL, cyR - cyL);
  console.log(`  · 结构比对：墨 ${inkLeft}（在线）vs ${inkRight}（离线）｜相对差 ${(inkGap * 100).toFixed(2)}%`
    + `｜重心 (${cxL.toFixed(1)}, ${cyL.toFixed(1)}) vs (${cxR.toFixed(1)}, ${cyR.toFixed(1)}) ⇒ 位移 ${shift.toFixed(2)}px`
    + `｜字节差 ${(ratio * 100).toFixed(3)}%`);
  if (ratio > 0.006) {
    failures.push(`离线与在线的像素差 ${(ratio * 100).toFixed(2)}% 超过 0.6%`
      + `（${differing} 字节，首个 @${firstDiff}，最大通道差 ${maxDelta}；${layoutNote}）⇒ 不是同一笔`);
  }
  if (inkLeft === 0 || inkRight === 0) {
    failures.push(`有一边根本没有墨（在线 ${inkLeft}／离线 ${inkRight}）⇒ 这一笔没画上`);
  } else if (inkGap > 0.03) {
    failures.push(`墨量相对差 ${(inkGap * 100).toFixed(2)}% 超过 3%（在线 ${inkLeft}／离线 ${inkRight}）⇒ 笔被裁或没画全`);
  }
  if (inkLeft > 0 && inkRight > 0 && shift > 2) {
    failures.push(`墨的重心位移 ${shift.toFixed(2)}px 超过 2px ⇒ 整笔挪位了`);
  }
  if (reloadBoard && typeof reloadBoard === "string") {
    const reloadBytes = Buffer.from(reloadBoard, "base64");
    let reloadDiff = 0;
    const reloadLength = rows === null ? Math.min(left.length, reloadBytes.length)
      : Math.min(rows * onlineSize.w * 4, left.length, reloadBytes.length);
    for (let index = 0; index < reloadLength; index += 1) {
      if (left[index] !== reloadBytes[index]) reloadDiff += 1;
    }
    const reloadRatio = reloadDiff / Math.max(1, reloadLength);
    console.log(`  · 断网重载后的画布 vs 在线：不同 ${reloadDiff} 字节（${(reloadRatio * 100).toFixed(3)}%）`
      + `｜${reloadRatio <= 0.006 ? "在 0.6% 容差内 ✓" : "超出容差 ✗"}`);
    if (reloadRatio > 0.006) {
      failures.push(`断网重载后的画布与在线差 ${(reloadRatio * 100).toFixed(2)}%（${reloadDiff} 字节）⇒ 重放的不是同一笔`);
    }
  }
}

await setServiceWorkerFetch(false);
if (swControl) swControl.socket.close();
await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
socket.close();
if (failures.length) {
  console.log(`  ✗ 离线落笔未达成：${failures.join("；")}`);
  process.exit(1);
}
console.log("  ✓ 离线落笔达成：断网能画、与在线的像素差在 0.6% 内、墨量/重心一致、且墨出自本地内核");
process.exit(0);
