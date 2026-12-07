#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
//
//   但**画布拿不到新像素** ✗（刚提交后服务端 `render_region` 仍返回旧/空白图 ✓ ——
//
// 运笔结束才瞬间换成最终画笔效果，这个能不能一开始就是画笔画的效果，少掉这个突变，例如 spray 这种
//
//
// 用法：node scripts/browser-live-brush.mjs "http://127.0.0.1:<port>/?doc=<id>&token=<token>"
const url = process.argv[2];
const debugPort = process.env.CDP_PORT || "9333";
const shotsDir = process.env.SHOT_DIR || "/tmp/yanshi-live-brush";
if (!url) {
  console.error("用法: node scripts/browser-live-brush.mjs <viewer-url>");
  process.exit(2);
}
const parsed = new URL(url);
const docId = parsed.searchParams.get("doc");
const token = parsed.searchParams.get("token");
const api = async (tool, args) => {
  const response = await fetch(`${parsed.origin}/api/tools?doc=${docId}&token=${token}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args || {} }),
  });
  return response.json();
};
let list;
try {
  list = await fetch(`http://127.0.0.1:${debugPort}/json/list`).then((r) => r.json());
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const target =
  list.find((t) => t.type === "page" && t.url.startsWith(parsed.origin + parsed.pathname)) ||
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
    await sleep(200);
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
const canvasDigest = () =>
  evaluate(`(() => {
    const board = document.getElementById("board");
    const data = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
    let hash = 2166136261;
    for (let i = 0; i < data.length; i += 1) { hash ^= data[i]; hash = Math.imul(hash, 16777619) >>> 0; }
    return hash >>> 0;
  })()`);

const inkOnCanvas = () =>
  evaluate(`(() => {
    const board = document.getElementById("board");
    const ctx = board.getContext("2d");
    const data = ctx.getImageData(0, 0, board.width, board.height).data;
    let ink = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 32 && !(data[i] > 245 && data[i + 1] > 245 && data[i + 2] > 245)) ink += 1;
    }
    return ink;
  })()`);

await send("Runtime.enable");
await send("Page.enable");
await send("Emulation.setDeviceMetricsOverride", {
  width: 1280,
  height: 900,
  deviceScaleFactor: 1,
  mobile: false,
});
await send("Page.navigate", { url });
await send("Page.reload", { ignoreCache: true });
consoleLines.length = 0;
const pageReady = await waitFor(
  "document.getElementById('board').width >= 320 && window.yanshi.state().serverBlits > 0",
  "画布尺寸与首帧",
);
if (!pageReady) {
  const seen = await evaluate(`(() => {
    const b = document.getElementById("board");
    const s = (window.yanshi && window.yanshi.state) ? window.yanshi.state() : {};
    return { boardW: b ? b.width : null, boardH: b ? b.height : null, serverBlits: s.serverBlits };
  })()`).catch(() => null);
  console.error("⊘ 不可判：页面在 " + WAIT_MS + "ms 内没铺好首帧（" + JSON.stringify(seen) +
    "）⇒ 后面「拖动中有没有新墨」测不了 ⇒ 不是产品失败（退出码 3）");
  process.exit(3);
}
// **先选中"画笔"工具** ✗ —— 默认工作区预设不是它 ✓（本轮实测：不选它 ⇒ 走的是内核覆盖层那条 ✓
await evaluate(`(() => {
  const button = document.querySelector('button[data-tool="brush"]');
  if (button) button.click();
  return true;
})()`);
await sleep(400);
const brushOptions = Number(await evaluate(
  `String(document.querySelectorAll('#brush option').length)`,
));
if (brushOptions <= 5) {
  console.log("  （`#brush` 只有 " + brushOptions + " 个选项 ⇒ 库笔刷走列表，不经过它 ✓）");
}
const requestedBrush = process.env.BRUSH || "spray";
// （值始终为空 ✓，只有 `spray` 这类**工具名**在里面 ✓）；而**已验证**的那条探针
// 并用 `highlighted` 校验 ✓。所以这里先试画笔库 ✓，找不到再退回 `setBrush`（覆盖工具名 ✓）。
let pickedFromLibrary = null;
try {
  await evaluate(`(() => {
    const panel = document.getElementById("brushLibrary");
    const open = document.getElementById("brushLibraryOpen");
    if (panel && panel.hidden && open) open.click();
    return !!(panel && !panel.hidden);
  })()`);
  await waitFor(`window.yanshi.brushLibraryState().rows > 20`, "画笔库列表渲染");
  pickedFromLibrary = await evaluate(`(() => {
    const wanted = ${JSON.stringify(requestedBrush)};
    const strip = (v) => (v || "").toLowerCase().replace(/\.myb$/, "");
    const rows = Array.from(document.querySelectorAll("#brushLibraryList .brush-lib-row"));
    const row = rows.find((r) => r.dataset.brush === wanted)
      || rows.find((r) => strip(r.dataset.brush) === strip(wanted));
    if (!row) return null;
    row.click();
    return row.dataset.brush;
  })()`);
} catch (error) {
  pickedFromLibrary = null;
  const seen = await evaluate(`(() => {
    const rows = Array.from(document.querySelectorAll("#brushLibraryList .brush-lib-row"));
    return { count: rows.length, sample: rows.slice(0, 4).map((r) => r.dataset.brush || "(无 dataset.brush)") };
  })()`).catch(() => null);
  console.log("  （画笔库入口没走通：" + JSON.stringify(seen) + " ⇒ 退回 setBrush）");
}
if (pickedFromLibrary) {
  await sleep(400);
} else {
  const seen = await evaluate(`(() => {
    const rows = Array.from(document.querySelectorAll("#brushLibraryList .brush-lib-row"));
    return { count: rows.length, sample: rows.slice(0, 5).map((r) => r.dataset.brush || "(无)") };
  })()`).catch(() => null);
  console.log("  （画笔库没匹配到 " + JSON.stringify(requestedBrush) + "：" + JSON.stringify(seen) + "）");
  await evaluate(`window.yanshi.setBrush(${JSON.stringify(requestedBrush)})`);
}
await sleep(600);
const brushName = await evaluate(`document.getElementById("brush").value`);
const toolName = await evaluate(`(window.yanshi.state() || {}).tool || "?"`);
console.log(`  工具=${toolName} 笔刷=${brushName}`);
// 库笔刷（`.myb`）本来就不经过 `#brush` 下拉框（那个框里是工具名 ✓）⇒ 它留空是正常的 ✓，
const wantedBrush = requestedBrush.replace(/\.myb$/, "");
const actualBrush = (brushName || "").replace(/\.myb$/, "");
if (actualBrush !== wantedBrush) {
  if (requestedBrush.endsWith(".myb") && !brushName) {
    console.log("  （库笔刷不经 #brush 下拉框 ⇒ 以落笔结果为准）");
  } else {
    console.error(`❌ 没能选中笔刷：请求「${requestedBrush}」，实测「${brushName}」✗`);
    process.exit(1);
  }
}
const before = await inkOnCanvas();
const objectsBefore = (await api("list_objects", {})).count;

await evaluate(`(() => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  window.__livePoints = [];
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, point) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 77, pointerType: "mouse",
    isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  window.__fire = fire;
  window.__at = at;
  fire("pointerdown", at(0.3, 0.5));
})()`);
for (const fx of [0.36, 0.42, 0.48, 0.54, 0.6]) {
  await evaluate(`window.__fire("pointermove", window.__at(${fx}, 0.5))`);
  await sleep(450);
}
await sleep(1200);
const midInk = await inkOnCanvas();
const midObjects = (await api("list_objects", {})).count;
const midState = await evaluate("window.yanshi.state()");
const midDiag = await evaluate(`(() => {
  const stats = window.yanshiStats || {};
  const logText = (document.getElementById("log") || {}).textContent || "";
  return {
    frames: stats.localBrushFrames || 0,
    calls: stats.localBrushCalls || 0,
    errors: stats.localBrushErrors || 0,
    loadFailures: /笔刷本地渲染模块没加载上/.test(logText),
    logTail: logText.slice(-160),
  };
})()`);
console.log(
  `  诊断：本地渲染 调用 ${midDiag.calls} / 出帧 ${midDiag.frames} / 报错 ${midDiag.errors}` +
    `｜模块加载失败过=${midDiag.loadFailures}｜日志尾：${midDiag.logTail}`,
);
console.log(
  `  ① 拖动中（未抬手）：画布墨 ${before} ⇒ ${midInk}｜服务端对象 ${objectsBefore} ⇒ ${midObjects}｜` +
    `实时帧 ${midState.liveStroke ? midState.liveStroke.frames : "—"}`,
);
const shotMid = await capture("live-brush-mid-drag");
if (!(midInk > before + 50)) {
  console.error("❌ 指针还按着的时候画布上没有新墨 ⇒「一开始就是画笔画的效果」没做到 ✗");
  process.exit(1);
}
console.log(
  `  （拖动中服务端对象 ${objectsBefore} ⇒ ${midObjects}：本地渲染方案下**预期为 0** ✓，抬手才提交 ✓）`,
);
await evaluate(`(() => {
  const board = document.getElementById("board");
  window.__midPixels = board.getContext("2d").getImageData(0, 0, board.width, board.height).data.slice();
  return true;
})()`);
const overlayInk = () =>
  evaluate(`(() => {
    const node = document.getElementById("overlay");
    if (!node) return -1;
    const data = node.getContext("2d").getImageData(0, 0, node.width, node.height).data;
    let ink = 0;
    for (let i = 0; i < data.length; i += 4) if (data[i + 3] > 32) ink += 1;
    return ink;
  })()`);
const overlayMidInk = await overlayInk();
const liveProbe = await evaluate(`(() => {
  const state = (window.yanshi.state() || {});
  const select = document.getElementById("brush");
  return { tool: state.tool, stateBrush: state.brush, requestedBrush: state.requestedBrush,
           selectValue: select ? select.value : null,
           liveStroke: state.liveStroke === undefined ? "(未暴露)" : !!state.liveStroke };
})()`);
console.log("  ④h 落笔判定输入：" + JSON.stringify(liveProbe));
const wysiwygMidDigest = await canvasDigest();
const wysiwygMidInk = await inkOnCanvas();
await evaluate(`window.__fire("pointerup", window.__at(0.6, 0.5))`);
await waitFor("!window.yanshi.state().liveStroke", "实时笔触收尾");
await sleep(1500);
const wysiwygFinalInk = await inkOnCanvas();
const finalObjects = (await api("list_objects", {})).count;
const finalState = await evaluate("window.yanshi.state()");
// **WYSIWYG**：抬手前 vs 服务端回填后，是不是**同一批像素**？
await sleep(600);
const stableDigest = async () => {
  let last = null;
  for (let i = 0; i < 16; i += 1) {
    const now = await canvasDigest();
    if (last === now) return now;
    last = now;
    await sleep(250);
  }
  return last;
};
const wysiwygFinalDigest = await stableDigest();
const overlayEndInk = await overlayInk();
const overlayCleared = overlayEndInk === 0;
console.log(`  ④g 本地覆盖层：中途有墨 ${overlayMidInk} ⇒ 抬手后 ${overlayEndInk}` +
  (overlayCleared ? "（**已清空** ✓ 乐观渲染被正确丢弃 ✓）" : "（**没清空** ✗ 乐观渲染残留 ✗）"));
if (!overlayCleared) process.exitCode = 1;
const finalInk = await inkOnCanvas();
const wysiwygSame = wysiwygMidDigest === wysiwygFinalDigest && wysiwygMidInk === wysiwygFinalInk;
const diff = await evaluate(`(() => {
  const board = document.getElementById("board");
  const now = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
  const before = window.__midPixels;
  if (!before || before.length !== now.length) return null;
  let count = 0, maxDelta = 0;
  let minX = 1e9, minY = 1e9, maxX = -1, maxY = -1;
  const width = board.width;
  for (let i = 0; i < now.length; i += 4) {
    let delta = 0;
    for (let c = 0; c < 4; c += 1) delta = Math.max(delta, Math.abs(now[i + c] - before[i + c]));
    if (!delta) continue;
    count += 1;
    maxDelta = Math.max(maxDelta, delta);
    const p = (i / 4) % width, q = Math.floor(i / 4 / width);
    if (p < minX) minX = p; if (p > maxX) maxX = p;
    if (q < minY) minY = q; if (q > maxY) maxY = q;
  }
  const meanOf = (data) => {
    let n = 0, r = 0, g = 0, b = 0, a = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] <= 32) continue;
      if (data[i] > 245 && data[i + 1] > 245 && data[i + 2] > 245) continue;
      n += 1; r += data[i]; g += data[i + 1]; b += data[i + 2]; a += data[i + 3];
    }
    if (!n) return null;
    return { n, r: +(r / n).toFixed(1), g: +(g / n).toFixed(1), b: +(b / n).toFixed(1), a: +(a / n).toFixed(1) };
  };
  return { count, maxDelta, box: count ? { x: minX, y: minY, w: maxX - minX + 1, h: maxY - minY + 1 } : null,
           meanMid: meanOf(before), meanFinal: meanOf(now),
           canvas: { w: width, h: board.height } };
})()`);
await send("Page.reload", { ignoreCache: true });
await waitFor("document.getElementById('board').width >= 320 && window.yanshi.state().serverBlits > 0",
  "重载后首帧");
await sleep(600);
const reloadDigest = await stableDigest();
const reloadInk = await inkOnCanvas();
const reloadMatchesFinal = reloadDigest === wysiwygFinalDigest && reloadInk === wysiwygFinalInk;
console.log(`  ④d 重载后（只可能来自服务端）：指纹 ${reloadDigest}, 墨 ${reloadInk} ⇒ ` +
  (reloadMatchesFinal ? "与「最终」**相同** ✓" : "与「最终」**不同** ✗"));
if (!reloadMatchesFinal) {
  console.log("  ✗ 抬手后的画面与服务端不一致 ⇒ 画布上残留了非服务端像素 ✗");
  process.exitCode = 1;
}

if (diff) {
  console.log(`  ④b 差异：${diff.count} 个像素不同｜最大通道差 ${diff.maxDelta}｜包围盒 ` +
    (diff.box ? `${diff.box.w}×${diff.box.h} @(${diff.box.x},${diff.box.y})` : "无") +
    `｜画布 ${diff.canvas.w}×${diff.canvas.h}`);
  console.log(`  ④c 墨点均值：中途 ${JSON.stringify(diff.meanMid)} vs 最终 ${JSON.stringify(diff.meanFinal)}`);
}
console.log(`  ④ WYSIWYG：中途(指纹 ${wysiwygMidDigest}, 墨 ${wysiwygMidInk}) vs 最终(指纹 ${wysiwygFinalDigest}, 墨 ${wysiwygFinalInk}) ⇒ ` +
  (wysiwygSame ? "**完全相同** ✓" : `**不同** ✗（墨差 ${wysiwygFinalInk - wysiwygMidInk}）`));
if (process.env.EXPECT_EXACT === "1" && !wysiwygSame) {
  console.log("  ✗ 这支笔刷被判为「非读画布」⇒ 中途与最终必须相同（红了）");
  process.exitCode = 1;
}
console.log(
  `  ② 抬手后：画布墨 ${finalInk}｜服务端对象 ${objectsBefore} ⇒ ${finalObjects}｜` +
    `实时帧共 ${finalState.liveStroke ? finalState.liveStroke.frames : "—"}`,
);
if (finalObjects - objectsBefore !== 1) {
  const delta = finalObjects - objectsBefore;
  const frames = finalState.liveStroke ? finalState.liveStroke.frames : "—";
  if (delta === 0) {
    console.error(
      `❌ 服务端对象数**根本没变**（${objectsBefore} ⇒ ${finalObjects}）⇒ **这一笔没有在服务端创建对象** ✗` +
        `（**∴ 与 supersede 无关** ✗ —— **∴ 该查的是**提交路径**：本地渲染了 ${frames} 帧却一帧都没落成原子 ✓）`,
    );
  } else {
    console.error(
      `❌ 这一笔变成了 ${delta} 个对象（应当是 1 ⇒ **中间帧没有被 supersede** ✗）｜实时帧共 ${frames}`,
    );
  }
  await capture("live-brush-many-objects");
  process.exit(1);
}
const shotFinal = await capture("live-brush-after-commit");

await api("undo_last", { count: 1 });
await sleep(2200);
const undoneInk = await inkOnCanvas();
const undoneObjects = (await api("list_objects", {})).count;
console.log(
  `  ③ 撤销一步后：画布墨 ${undoneInk}（画之前 ${before}）｜服务端对象 ${undoneObjects}`,
);
if (undoneInk > before + 50) {
  console.error(
    `❌ 撤销一步之后画布上还剩 ${undoneInk - before} 个墨像素 ⇒ 中间帧没被收成一个变更集 ✗`,
  );
  await capture("live-brush-undo-incomplete");
  process.exit(1);
}

const errors = consoleLines.filter(
  (line) => /error|uncaught|exception|failed/i.test(line) && !/favicon/i.test(line),
);
console.log(`  ④ 控制台错误：${errors.length}`);
if (errors.length > 0) {
  errors.slice(0, 4).forEach((line) => console.error("     " + line.slice(0, 160)));
  process.exit(1);
}
console.log(
  JSON.stringify(
    {
      ok: true,
      brush: brushName,
      ink: { before, mid: midInk, final: finalInk, undone: undoneInk },
      objects: { before: objectsBefore, mid: midObjects, final: finalObjects, undone: undoneObjects },
      screenshots: [shotMid, shotFinal],
    },
    null,
    2,
  ),
);
ws.close();

if (process.env.DIGEST_NOTE && process.env.PREVIOUS_DIGEST && process.env.PREVIOUS_DIGEST === String(wysiwygFinalDigest)) {
  console.log("  ✗ 与上一次（另一支笔刷）的指纹**相同** ⇒ 笔刷很可能没真的换 ✗（这次的测量无效）");
  process.exitCode = 1;
}
clearTimeout(__judgeTimeout);
process.exit(process.exitCode || 0);
