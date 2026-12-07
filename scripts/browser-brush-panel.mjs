#!/usr/bin/env node
// criterion-target: server  ## 运行器据此决定是否注入 render=client（色块来自服务端资产 list_palette_colors（本地没有））
import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
//
// 用法：node scripts/browser-brush-panel.mjs "http://127.0.0.1:<port>/?doc=<id>&token=<token>"
const url = process.argv[2];
const debugPort = process.env.CDP_PORT || "9333";
const shotsDir = process.env.SHOT_DIR || "/tmp/yanshi-brush-panel";
if (!url) {
  console.error("用法: node scripts/browser-brush-panel.mjs <viewer-url>");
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
const pressKey = (key) =>
  evaluate(`(() => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(key)}, bubbles: true }));
    return true;
  })()`);

await send("Runtime.enable");
await send("Page.enable");
await send("Page.navigate", { url });
await send("Page.reload", { ignoreCache: true });
consoleLines.length = 0; // 从这里开始才算我们的（浏览器里可能还挂着上一次的页面 ✓）
if (!(await waitFor("typeof window.yanshiBrushArea === 'object' && typeof window.yanshiDock === 'object'", "查看器就绪"))) {
  process.exit(3);
}

const before = await evaluate(`(() => ({
  brush: document.getElementById("brush").value,
  color: document.getElementById("color").value,
  smooth: document.getElementById("smooth").checked,
}))()`);
const collapse = await evaluate(`(() => {
  window.yanshiBrushArea.setCollapsed(true);
  const controls = Array.from(document.querySelectorAll(".brush-control"));
  const hidden = controls.filter((node) => node.offsetParent === null).length;
  return { controls: controls.length, hidden, collapsed: window.yanshiBrushArea.collapsed() };
})()`);
const after = await evaluate(`(() => ({
  brush: document.getElementById("brush").value,
  color: document.getElementById("color").value,
  smooth: document.getElementById("smooth").checked,
}))()`);
await evaluate("window.yanshiBrushArea.setCollapsed(false)");
const expanded = await evaluate(`(() => {
  const controls = Array.from(document.querySelectorAll(".brush-control"));
  return { visible: controls.filter((node) => node.offsetParent !== null).length, controls: controls.length };
})()`);
console.log(
  `  ① 折叠：${collapse.hidden}/${collapse.controls} 个控件隐藏；展开后 ${expanded.visible}/${expanded.controls} 可见`,
);
if (!(collapse.controls > 5 && collapse.hidden === collapse.controls)) {
  console.error("❌ 折叠之后仍有画笔控件可见 ⇒「可隐藏」没做到 ✗");
  await capture("brush-area-collapse-failed");
  process.exit(1);
}
if (expanded.visible !== expanded.controls) {
  console.error("❌ 展开之后控件没全回来 ✗");
  process.exit(1);
}
if (JSON.stringify(before) !== JSON.stringify(after)) {
  console.error(`❌ 折叠把状态改了 ✗（之前 ${JSON.stringify(before)}、之后 ${JSON.stringify(after)}）`);
  process.exit(1);
}
const shotCollapsed = await capture("brush-area-collapsed");

await pressKey("p");
await sleep(300);
const afterP = await evaluate(`(() => ({
  open: window.yanshiDock.isOpen(),
  palette: !!document.querySelector("#cardPalette.asset-dock-target"),
  texture: !!document.querySelector("#cardTexture.asset-dock-target"),
}))()`);
await pressKey("Escape");
await sleep(250);
const afterEsc = await evaluate("window.yanshiDock.isOpen()");
await pressKey("t");
await sleep(300);
const afterT = await evaluate(`(() => ({
  open: window.yanshiDock.isOpen(),
  texture: !!document.querySelector("#cardTexture.asset-dock-target"),
}))()`);
console.log(
  `  ② 快捷键：P ⇒ 开=${afterP.open} 调色板高亮=${afterP.palette}；Esc ⇒ 开=${afterEsc}；` +
    `T ⇒ 开=${afterT.open} 纹理高亮=${afterT.texture}`,
);
if (!afterP.open || !afterP.palette) {
  console.error("❌ 按 P 没有把调色板浮出来 ✗");
  await capture("shortcut-palette-failed");
  process.exit(1);
}
if (afterEsc) {
  console.error("❌ 按 Esc 没有收起浮层 ✗");
  process.exit(1);
}
if (!afterT.open || !afterT.texture) {
  console.error("❌ 按 T 没有把纹理浮出来 ✗");
  await capture("shortcut-texture-failed");
  process.exit(1);
}
const shotDock = await capture("dock-texture-focused");

await evaluate("window.yanshiDock.open()");
await waitFor("document.querySelectorAll('#paletteSwatches button').length > 0", "调色板色块", 20000);
const autoCloseOn = await evaluate("window.yanshiDock.autoClose()");
const closedAfterPick = await evaluate(`(() => {
  const chip = document.querySelector("#paletteSwatches button");
  chip.click();
  return !window.yanshiDock.isOpen();
})()`);
await evaluate("window.yanshiDock.open()");
const staysOpen = await evaluate(`(() => {
  window.yanshiDock.setAutoClose(false);
  const chips = document.querySelectorAll("#paletteSwatches button");
  chips[chips.length - 1].click();
  return window.yanshiDock.isOpen();
})()`);
console.log(
  `  ③ 用完即收：默认勾选=${autoCloseOn}｜取色后收起=${closedAfterPick}｜取消勾选后取色仍开着=${staysOpen}`,
);
if (!autoCloseOn || !closedAfterPick) {
  console.error("❌ 勾着「用完即收」时取完色浮层没收起 ✗");
  await capture("dock-autoclose-failed");
  process.exit(1);
}
if (!staysOpen) {
  console.error("❌ 取消勾选之后取色还是把浮层收走了 ⇒ 那个开关不管事 ✗");
  process.exit(1);
}
await evaluate("window.yanshiDock.setAutoClose(true)");
const shotFinal = await capture("dock-after-pick");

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
      collapse: { controls: collapse.controls, hidden: collapse.hidden, visibleAfterExpand: expanded.visible },
      shortcuts: { p: afterP, t: afterT, escClosed: afterEsc },
      autoClose: { defaultOn: autoCloseOn, closedAfterPick, staysOpenWhenOff: staysOpen },
      screenshots: [shotCollapsed, shotDock, shotFinal],
    },
    null,
    2,
  ),
);
ws.close();
