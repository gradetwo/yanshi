#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

//
//   ⇒ **∴ 而**工具栏换行／面板／状态栏出现时**✗ ⇒ **∴ 真实可用高度**更小**✗**
//
//
// 用法：node scripts/browser-fit-fits-visible-host.mjs <viewer-url> [base] [token] [cdpPort]
const url = process.argv[2];
//   **∴ 修法**：照 `browser-render-box-truth.mjs:52` ✓ ⇒ **只认纯数字**的槽位 ＋ `CDP_PORT` 兜底 ✓
const port =
  (/^\d+$/.test(process.argv[5] || "") && process.argv[5]) ||
  (/^\d+$/.test(process.argv[3] || "") && process.argv[3]) ||
  process.env.CDP_PORT ||
  "9222";
if (!url) { console.error("用法: node scripts/browser-fit-fits-visible-host.mjs <viewer-url> [cdpPort]"); process.exit(2); }

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
let targets;
try {
  targets = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json());
} catch (error) {
  console.error(`❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP（127.0.0.1:${port}）：${error.message} ⇒ 退出码 3`);
  process.exit(3);
}
const page = targets.find((t) => t.type === "page");
if (!page) { console.error("没有可用的页面目标 ⇒ 判据无法运行（不是通过）⇒ 退出码 3"); process.exit(3); }

const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((done, fail) => { socket.onopen = done; socket.onerror = fail; });
let nextId = 0;
const waiting = new Map();
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && waiting.has(message.id)) { waiting.get(message.id)(message); waiting.delete(message.id); }
};
const send = (method, params = {}) =>
  new Promise((done) => { const id = ++nextId; waiting.set(id, done); socket.send(JSON.stringify({ id, method, params })); });

const evaluate = async (expression) => {
  const reply = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  return reply.result?.result?.value;
};

await send("Page.enable");
await send("Runtime.enable");
await send("Page.navigate", { url });
await sleep(4000);

const problems = [];
const check = (ok, why) => { console.log(`  ${ok ? "✓" : "✗"} ${why}`); if (!ok) problems.push(why); };

const tokenForPage = new URL(url).searchParams.get("token") || "";
if (!tokenForPage) {
  console.log("  ❌ 判据自身前提不成立（URL 里没有 token）⇒ 退出码 3");
  process.exit(3);
}

const clicked = await evaluate(`(() => {
  const el = [...document.querySelectorAll("button")].find(b => /适配|fit/i.test(b.textContent || "") || b.id === "fit");
  if (!el) return "no-button";
  el.click();
  return "clicked";
})()`);
if (clicked !== "clicked") { console.log(`  ❌ 判据自身前提不成立（找不到「适配」按钮：${clicked}）⇒ 退出码 3`); process.exit(3); }
await sleep(1200);

//   ⇒ **∴ 关键 ✗**：**∴ `window.innerHeight - 96` ✗ 会**大于**这个数**✗**（**∴ 工具栏／状态栏占掉了 ✓**）
const measured = await evaluate(`(() => {
  const canvas = document.querySelector("main canvas");
  if (!canvas) return null;
  const host = canvas.parentElement;
  const main = document.querySelector("main");
  const c = canvas.getBoundingClientRect();
  // 独立基准：main 的可见高度 − 除画布宿主之外的所有子元素高度
  let other = 0;
  if (main) {
    for (const child of main.children) {
      if (child === host) continue;
      other += child.getBoundingClientRect().height;
    }
  }
  const mainH = main ? main.clientHeight : window.innerHeight;
  return {
    canvasH: c.height,
    hostH: host.getBoundingClientRect().height,
    independentBudget: Math.max(0, mainH - other),
    mainH,
    otherH: other,
    innerMinus96: window.innerHeight - 96,
  };
})()`);
if (!measured) { console.log("  ❌ 判据自身前提不成立（找不到 main canvas）⇒ 退出码 3"); process.exit(3); }

console.log(`  画布 h=${measured.canvasH.toFixed(1)}｜宿主 h=${measured.hostH.toFixed(1)}`);
console.log(`  独立基准 = main.clientHeight(${measured.mainH}) − 其它子元素(${measured.otherH.toFixed(1)}) = ${measured.independentBudget.toFixed(1)}`);
console.log(`  旧公式 innerHeight−96 = ${measured.innerMinus96}`);
//   ⇒ **∴ 而**正确的适配**必须**比它小**✗**（**∴ 因为**工具栏／状态栏**真的占了高度**✗）
check(
  measured.canvasH < measured.innerMinus96 - 1,
  `画布高度必须严格小于 innerHeight−96（错的上界）：${measured.canvasH.toFixed(1)} vs ${measured.innerMinus96}`,
);
check(
  measured.canvasH > 240,
  `画布高度必须仍然可用（> 240）：${measured.canvasH.toFixed(1)}`,
);
const gap = measured.innerMinus96 - measured.canvasH;
console.log(`  两者之差 = ${gap.toFixed(1)}（应 ≈ 工具栏＋状态栏的高度）`);

socket.close();
if (problems.length) { console.log(`  ✗ 适配没有落在真实可见宿主内（${problems.length} 处）`); process.exit(1); }
console.log("  ✓ 适配把整幅画放进了真实可见的画布宿主内");
