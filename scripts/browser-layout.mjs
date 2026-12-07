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
// 用法：node scripts/browser-layout.mjs "http://127.0.0.1:<port>/?doc=<id>&token=<token>"
const url = process.argv[2];
const debugPort = process.env.CDP_PORT || "9333";
const shotsDir = process.env.SHOT_DIR || "/tmp/yanshi-layout";
if (!url) {
  console.error("用法: node scripts/browser-layout.mjs <viewer-url>");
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
if (!(await waitFor("typeof window.yanshiRightTabs === 'object' && typeof window.yanshiDock === 'object'", "查看器就绪"))) {
  process.exit(3);
}
//      height=240｜模式=客户端优先｜wasm=true kernelReady=true lastArea=76800 内核 tile 读写=8`
//     **"画布内部分辨率 = **视口的文档像素数**（内核 1:1 渲染），CSS 显示尺寸由 `applyDisplaySize` 决定"**
//
//（`yanshi.serverRender` 不在 `localStorage` 里 ⇒ 加载内核 ✓），此时"服务端补过一次像素"**不是**
//      `renderViewport` ✓；`browser-ui-check` 早就拿它当"内核就绪"的判据 ✓ ⇒ 与既有约定一致 ✓）；
//     ⇒ **∴ 而**页面的 `serverRenderPreferred()`（`viewer-app.js:34` ✓）**是**复合的**✗**：
//
//   **∴ 根因 ✗**：**本判据的 `serverRenderOn` **只读 `localStorage`**✗
//     ＋ **∴ 而**产品的 `serverRenderPreferred()`（**`viewer-app.js:56` ✓）**有**三档**✗：
//       ⇒ **∴ ① ★ URL 参数**最高优先**✗ ★**：** `?render=client` ⇒ **强制客户端内核** ✓（**页面第 71 行 ✓）
//         ⇒ **∴ ②** 否则看 `localStorage.getItem("yanshi.serverRender")` ✓
//             ＋ **∴ 于是**：**URL 里有 `?render=client`**✗ 而**本判据**只看了第 ② 档**
//         **∴ ①** `?render=client` ⇒ 强制客户端｜`?render=server` ⇒ 强制服务端 ✓
//           **∴ ②** 否则 `localStorage["yanshi.serverRender"]`（**`"1"` ⇒ 服务端 ✓）
const serverRenderOn = `(() => {
  try {
    if (typeof window !== "undefined" && window.__pwaLocalOnly === true) return false;
    const param = new URLSearchParams(location.search).get("render");
    if (param === "client") return false;
    if (param === "server") return true;
    const stored = localStorage.getItem("yanshi.serverRender");
    return stored === null ? true : stored === "1";
  } catch (error) { return true; }
})()`;
const sizeOkExpr = [
  "(() => {",
  "  const b = document.getElementById('board');",
  "  const st = window.yanshi.state();",
  "  const vp = st.viewport || {};",
  "  return !!(vp.w > 0 && vp.h > 0 && b.width === vp.w && b.height === vp.h);",
  "})()",
].join("\n");
if (!(await waitFor(
  `(() => {
     if (!(${sizeOkExpr})) return false;
     const st = window.yanshi.state();
     if (${serverRenderOn}) return st.serverBlits > 0;
     const stats = window.yanshiStats || {};
     if (stats.wasm !== true || window.yanshiKernelReady !== true) return false;
     const kernel = window.yanshi.kernelStats ? window.yanshi.kernelStats() : null;
     return (stats.lastArea | 0) > 0
            && !!kernel && ((kernel.cache_misses | 0) + (kernel.cache_hits | 0)) > 0;
   })()`,
  "画布尺寸与首帧",
  20000,
))) {
  const diag = await evaluate(`(() => {
    const b = document.getElementById("board");
    const stats = window.yanshiStats || {};
    const out = { width: b && b.width, height: b && b.height, styleWidth: b && b.style.width,
                  shownWidth: b ? Math.round(b.getBoundingClientRect().width) : null,
                  mode: ${serverRenderOn} ? "服务端" : "客户端优先" };
    try {
      const st = window.yanshi.state();
      out.viewport = st.viewport;
      out.docSize = st.docSize;
      out.zoom = st.displayScale;
      out.sizeOk = ${sizeOkExpr};
      out.serverBlits = st.serverBlits;
    } catch (e) { out.serverBlits = "取不到: " + e; }
    out.wasm = stats.wasm === true;
    out.kernelReady = window.yanshiKernelReady === true;
    out.lastArea = stats.lastArea | 0;
    try {
      const kernel = window.yanshi.kernelStats ? window.yanshi.kernelStats() : null;
      out.kernelTiles = kernel ? ((kernel.cache_misses | 0) + (kernel.cache_hits | 0)) : null;
    } catch (e) { out.kernelTiles = "取不到: " + e; }
    return out;
  })()`);
  console.error(`❌ 画布尺寸与首帧没就绪 ⇒ board=${diag.width}×${diag.height}（应 == 视口的**文档像素数** ✓；默认 300×150 必红 ✓）视口=${JSON.stringify(diag.viewport)}（文档=${JSON.stringify(diag.docSize)} 缩放=${diag.zoom} CSS=${JSON.stringify(diag.styleWidth)}／rect=${diag.shownWidth}）⇒ 尺寸这一层${diag.sizeOk ? "成立 ✓" : "不成立 ✗"}｜模式=${diag.mode} ⇒ 服务端模式需 serverBlits>0（实测 ${diag.serverBlits} ✓）｜客户端模式需内核画过（wasm=${diag.wasm} kernelReady=${diag.kernelReady} lastArea=${diag.lastArea} 内核 tile 读写=${diag.kernelTiles}，四者都需成立 ✓）`);
  process.exit(1);
}

const scroll = await evaluate(`(() => {
  const aside = document.querySelector("aside");
  const stage = document.querySelector(".stage");
  const before = window.scrollY;
  window.scrollTo(0, 600);
  const moved = window.scrollY - before;
  window.scrollTo(0, before);
  return {
    pageScrollMoved: moved,
    docOverflow: document.documentElement.scrollHeight - window.innerHeight,
    asideScrolls: aside.scrollHeight - aside.clientHeight,
    asideClipped: aside.getBoundingClientRect().bottom > window.innerHeight + 2,
    asideOverflowY: getComputedStyle(aside).overflowY,
    stageOverflowX: stage ? stage.scrollWidth - stage.clientWidth : null,
  };
})()`);
console.log(
  `  ① 滚动：试着往下滚 ${scroll.pageScrollMoved}px（0 = 锁死 ✓）；文档多出 ${scroll.docOverflow}px；` +
    `右栏内部可滚 ${scroll.asideScrolls}px`,
);
if (scroll.asideClipped && !(scroll.asideScrolls > 0 && ["auto", "scroll"].includes(scroll.asideOverflowY))) {
  console.error(
    "❌ 右栏内容超出视口且不可滚 ⇒ 用户会「看不全，也不能滚动」✗（asideScrolls=" +
      scroll.asideScrolls + "px｜overflowY=" + scroll.asideOverflowY + "）",
  );
  process.exit(1);
}
if (scroll.pageScrollMoved !== 0 || scroll.docOverflow > 2) {
  console.error("❌ 整页还能滚 ⇒「垂直方向锁死」没做到 ✗");
  await capture("layout-page-scrolls");
  process.exit(1);
}

const tabStates = {};
let movedOut = null; // 循环内赋值 ✓；循环外仍可见 ✓（取最后一次迭代的值 ✓，与汇总语义一致 ✓）
let expectedTotal = null;
for (const key of ["history", "assets", "file", "diag", "paint"]) {
  const state = await evaluate(`(() => { window.yanshiRightTabs.show(${JSON.stringify(key)}); return window.yanshiRightTabs.state(); })()`);
  tabStates[key] = state;
  const total = state.counts.reduce((sum, item) => sum + item.cards, 0);
  console.log(
    `  ② tab「${key}」⇒ 可见卡 ${state.visibleCards} 张（该窗格 ${state.counts.find((c) => c.key === key).cards} 张，全部合计 ${total} 张）`,
  );
  if (state.active !== key) {
    console.error(`❌ 切到「${key}」之后活动窗格是「${state.active}」✗`);
    process.exit(1);
  }
  if (state.visibleCards !== state.counts.find((c) => c.key === key).cards) {
    console.error(`❌「${key}」窗格里可见卡数与应有卡数不一致 ⇒ 有卡没挂上/没藏起来 ✗`);
    await capture("layout-tab-mismatch");
    process.exit(1);
  }
  if (expectedTotal === null) expectedTotal = total;
  if (total !== expectedTotal) {
    console.error(`❌ 面板里的卡片总数跨 tab 变了：首轮 ${expectedTotal} 张 ⇒ 本轮 ${total} 张 ⇒ 搬卡时丢了卡 ✗`);
    await capture("layout-lost-card");
    process.exit(1);
  }
  movedOut = await evaluate(`(() => {
    const ids = ["newDoc", "openDoc", "exportPng", "projectExport", "projectImport"];
    const menu = document.getElementById("fileMenuBody");
    return {
      inMenu: ids.filter((id) => menu && menu.contains(document.getElementById(id))),
      inAside: ids.filter((id) => document.querySelector("aside") && document.querySelector("aside").contains(document.getElementById(id))),
      fileTabHidden: (() => { const tab = document.querySelector('#rightTabs button[data-tab="file"]');
        return tab ? tab.hidden : null; })(),
    };
  })()`);
  if (movedOut.inAside.length > 0) {
    console.error(`❌ 信息面板里还留着 ${movedOut.inAside.join(", ")} ⇒ 没搬出去 ✗`);
    process.exit(1);
  }
  if (movedOut.inMenu.length !== 5) {
    console.error(`❌ 只搬进菜单 ${movedOut.inMenu.length}/5 个控件 ⇒ 有控件在搬运中丢了 ✗`);
    await capture("layout-move-lost-control");
    process.exit(1);
  }
}
await evaluate("window.yanshiRightTabs.show('assets')");
const shotTabs = await capture("layout-tabs-assets");

const zoomTo = async (percent) => {
  await evaluate(`(() => {
    const box = document.getElementById("zoomInput");
    box.value = ${JSON.stringify(String(percent))};
    box.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await sleep(800);
};
const metrics = () =>
  evaluate(`(() => {
    const stage = document.querySelector(".stage");
    const board = document.getElementById("board");
    const width = Math.round(board.getBoundingClientRect().width);
    const client = stage.clientWidth;
    const before = stage.scrollLeft;
    stage.scrollLeft = 60;
    const canScroll = stage.scrollLeft !== before;
    stage.scrollLeft = before;
    const live = window.yanshi && window.yanshi.state ? window.yanshi.state() : null;
    return {
      boardWidth: width,
      stageClient: client,
      overflow: width - client,
      canScroll,
      docW: live && live.docSize ? live.docSize.w : board.width,
      zoom: live ? live.zoom : null,
      viewport: live ? live.viewport : null,
      pageStillLocked: document.documentElement.scrollHeight - window.innerHeight <= 2,
    };
  })()`);
await zoomTo(400);
const zoomed = await metrics();
await evaluate(`document.getElementById("zoomFit").click()`);
await sleep(800);
const fitted = await metrics();
console.log(
  `  ③ 缩放：400% ⇒ 画布 ${zoomed.boardWidth}px vs 舞台 ${zoomed.stageClient}px（溢出 ${zoomed.overflow}，能滚=${zoomed.canScroll}）` +
    `；适配 ⇒ 画布 ${fitted.boardWidth}px vs 舞台 ${fitted.stageClient}px（溢出 ${fitted.overflow}）`,
);
const zoomedView = zoomed.viewport;
const fittedView = fitted.viewport;
console.log(
  `  ③ 结构：文档 ${zoomed.docW}px｜400% zoom=${zoomed.zoom}、viewport=${zoomedView && zoomedView.w}px；` +
    `适配 zoom=${fitted.zoom}、viewport=${fittedView && fittedView.w}px`,
);
if (typeof zoomed.zoom !== "number" || Math.abs(zoomed.zoom - 4) > 0.05) {
  console.error(`❌ 400% 没有把显示比例变成 4×（实测 ${zoomed.zoom}）⇒ 数值入口没生效 ✗`);
  await capture("layout-zoom-not-applied");
  process.exit(1);
}
if (!zoomedView || !(zoomedView.w < zoomed.docW)) {
  console.error(
    `❌ 放大后视口仍覆盖整幅文档（viewport.w=${zoomedView && zoomedView.w}、docW=${zoomed.docW}）⇒ 画布内部无处可平移 ✗`,
  );
  await capture("layout-no-inner-viewport");
  process.exit(1);
}
if (!fittedView || fittedView.w !== fitted.docW) {
  console.error(
    `❌ 适配后视口没有覆盖整幅文档（viewport.w=${fittedView && fittedView.w}、docW=${fitted.docW}）✗`,
  );
  await capture("layout-fit-not-whole");
  process.exit(1);
}
if (!zoomed.pageStillLocked) {
  console.error("❌ 放大把整页顶开了 ⇒ 垂直锁死被破坏 ✗");
  process.exit(1);
}
if (fitted.overflow > 2) {
  console.error(`❌ 回到 100% 之后画布仍比舞台宽 ${fitted.overflow}px ⇒ fit 不再"正好塞满" ✗`);
  process.exit(1);
}
const shotZoom = await capture("layout-zoomed-stage-scrolls");

const dockFlow = await evaluate(`(() => {
  const where = (id) => {
    const node = document.getElementById(id);
    const parent = node && node.parentNode;
    return parent ? (parent.id || parent.dataset.pane || parent.className || parent.tagName) : null;
  };
  window.yanshiRightTabs.show("assets");
  const before = { palette: where("cardPalette"), texture: where("cardTexture") };
  window.yanshiDock.open();
  const open = { palette: where("cardPalette"), texture: where("cardTexture") };
  window.yanshiDock.close();
  const after = { palette: where("cardPalette"), texture: where("cardTexture") };
  return { before, open, after, pane: document.querySelector('.tab-pane[data-pane="assets"]') ? "assets" : null };
})()`);
console.log(
  `  ④ 浮层：浮出前 ${dockFlow.before.palette}/${dockFlow.before.texture}` +
    ` ⇒ 浮出时 ${dockFlow.open.palette}/${dockFlow.open.texture}` +
    ` ⇒ 收起后 ${dockFlow.after.palette}/${dockFlow.after.texture}`,
);
if (dockFlow.open.palette !== "assetDockBody" || dockFlow.open.texture !== "assetDockBody") {
  console.error("❌ 点了「素材」之后卡没搬进浮层 ✗");
  process.exit(1);
}
if (dockFlow.after.palette !== "assets" || dockFlow.after.texture !== "assets") {
  console.error("❌ 收起之后卡没回到「素材」窗格 ⇒ 它们跑到别处去了 ✗（搬卡顺序那条取舍的判据 ✓）");
  await capture("layout-dock-homes-wrong");
  process.exit(1);
}
const shotDock = await capture("layout-dock-and-tabs");

const errors = consoleLines.filter(
  (line) => /error|uncaught|exception|failed/i.test(line) && !/favicon/i.test(line),
);
console.log(`  ⑤ 控制台错误：${errors.length}`);
if (errors.length > 0) {
  errors.slice(0, 4).forEach((line) => console.error("     " + line.slice(0, 160)));
  process.exit(1);
}
console.log(
  JSON.stringify(
    {
      ok: true,
      scroll,
      tabs: Object.fromEntries(Object.entries(tabStates).map(([key, value]) => [key, value.visibleCards])),
      movedToFileMenu: movedOut,
      stageScroll: { zoomed: zoomed.overflow, fitted: fitted.overflow, canScroll: zoomed.canScroll, pageStillLocked: zoomed.pageStillLocked },
      dockHomes: dockFlow,
      screenshots: [shotTabs, shotZoom, shotDock],
    },
    null,
    2,
  ),
);
ws.close();
