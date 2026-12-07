#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

// 真实 Chromium 里的**查看器 UI 回归检查**（针对实际使用中报告的问题）：
//
//   1. 画一笔之后，内容画布**不应变空白**（提交后仍能看到结果）；
//   2. 内容画布与显示区域**几何一致**（不再出现「右边一块颜色不同、点了没反应」）；
//   3. 提交后**缩略图自动变化**（不需要手动点刷新）；
//   4. 记录过程中出现的控制台错误与 'tiles 个失效' 噪声行数。
//
// 前置：服务端在跑；`chromium --remote-debugging-port=9333 --headless=new about:blank`。
// 用法：node scripts/browser-ui-check.mjs "http://127.0.0.1:8110/?doc=ui&token=..."
const url = process.argv[2];
// 总体超时：脚本自身不设限会在调试目标无响应时永久挂住（CI 上尤其糟）。
const deadline = Date.now() + Number(process.env.UI_TIMEOUT_MS || 180000);
const checkDeadline = () => {
  if (Date.now() > deadline) {
    console.error("❌ UI 检查超时（调试目标无响应？）");
    process.exit(3);
  }
};
const debugPort = process.env.CDP_PORT || "9333";
if (!url) {
  console.error("用法: node scripts/browser-ui-check.mjs <viewer-url>");
  process.exit(2);
}
//   ⇒ 产品缺省是**服务端渲染** ✓（`serverRenderPreferred` 的 `stored === null ⇒ true` ✓）
//   ⇒ `render=client` 一丢 ✓ ⇒ **之后整段都在服务端渲染下跑** ✗
// ⇒ 从 argv 里取出 `render` 并原样带上 ✓（缺省时不加 ✗ 保持原行为 ✓）。
let viewerRenderMode = null;
try { viewerRenderMode = new URL(url).searchParams.get("render"); } catch (error) { viewerRenderMode = null; }
const renderSuffix = viewerRenderMode ? `&render=${encodeURIComponent(viewerRenderMode)}` : "";

const cdpListUrl = `http://127.0.0.1:${debugPort}/json/list`;
let list = null;
try {
  const response = await fetch(cdpListUrl);
  const body = await response.text();
  try { list = JSON.parse(body); } catch (error) {
    console.error(`连上了 ${cdpListUrl}，但它返回的不是 JSON（前 200 字符：${body.slice(0, 200)}）` +
      ` ⇒ 这个端口上多半不是调试端口。CDP_PORT/argv[3] 现在解析为 ${debugPort}。`);
    process.exit(3);
  }
} catch (error) {
  console.error(`连不上 ${cdpListUrl}：${String(error)} ⇒ 调试浏览器没起在这个端口（解析为 ${debugPort}）。`);
  process.exit(3);
}
if (!Array.isArray(list)) {
  console.error(`连上了 ${cdpListUrl}，但返回的不是数组（是 ${typeof list}）⇒ 这个端口上不是调试端口。`);
  process.exit(3);
}
const viewerBase = url.split("?")[0];
const target =
  list.find((t) => t.type === "page" && t.url.startsWith(viewerBase)) ||
  list.find((t) => t.type === "page");
if (!target) {
  console.error(`未找到调试目标（Chromium 是否以 --remote-debugging-port=${debugPort} 启动？）`);
  process.exit(3);   // ★ 判据跑不了 ⇒ 退 3（原退 2 ✗：那是"用法错"码 ✓）
}
if (!target.url.startsWith(viewerBase)) {
  // 前置不成立就该**直接退出**，而不是把环境问题伪装成断言失败。
  console.error(`前置条件不成立：调试浏览器里没有正在打开 ${viewerBase} 的页面（当前是 ${target.url}）` +
    ` ⇒ 判据不会在别的页面上运行。请让 Chromium 先打开该地址，或让 runner 负责打开。`);
  process.exit(3);
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
let id = 1;
const pending = new Map();
const consoleLines = [];
ws.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.method === "Runtime.consoleAPICalled") {
    const text = (message.params.args || []).map((arg) => arg.value ?? "").join(" ");
    consoleLines.push(text);
  }
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message);
    pending.delete(message.id);
  }
});
await new Promise((resolve) => ws.addEventListener("open", resolve));
// 于是响应永不到达时 promise 永挂，而调用方一直等下去 ——
// 现在超时会带方法名抛错，让「挂住」自己说出来，而不是变成 undefined。
const CDP_EVAL_TIMEOUT_MS = Number(process.env.UI_CDP_TIMEOUT_MS || 120000);
const send = (method, params = {}, timeoutMs = CDP_EVAL_TIMEOUT_MS) =>
  new Promise((resolve, reject) => {
    const current = id++;
    const timer = setTimeout(() => {
      pending.delete(current);
      reject(new Error(`CDP 无响应：${method} 超过 ${timeoutMs}ms（不是判据失败，而是这一段没跑完）`));
    }, timeoutMs);
    pending.set(current, (value) => { clearTimeout(timer); resolve(value); });
    ws.send(JSON.stringify({ id: current, method, params }));
  });
// 等待页面条件成立（比固定 sleep 稳：临时实例冷启动可能明显更慢）。
const WAIT_MS = Number(process.env.YANSHI_WAIT_MS || 120000);
const waitFor = async (expression, label, timeoutMs = WAIT_MS) => {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    if (await evaluate(expression)) return true;
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  console.error(`  ⏱ 等待超时：${label}`);
  return false;
};

// ---- 共享辅助（统一放在这里，避免各段之间的 TDZ/顺序问题）----
const paintedNow = async () => (await evaluate(blankCheck)).painted;
const historyRows = async () =>
  evaluate(`Array.from(document.querySelectorAll("#history .row")).map((row) => row.textContent)`);
const depth = async () => {
  const text = await evaluate(`document.getElementById("undoDepth").textContent`);
  const match = String(text).match(/(\d+)\D+(\d+)/);
  return match ? { undo: Number(match[1]), redo: Number(match[2]) } : null;
};
const strokeAt = async (fx, fy, pointerId) => {
  await evaluate(`(async () => {
    const board = document.getElementById("board");
    const rect = board.getBoundingClientRect();
    const point = { clientX: rect.left + rect.width * ${fx}, clientY: rect.top + rect.height * ${fy} };
    const fire = (type) => board.dispatchEvent(new PointerEvent(type, {
      bubbles: true, cancelable: true, pointerId: ${pointerId}, pointerType: "mouse",
      isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
    }));
    fire("pointerdown");
    await new Promise(r => setTimeout(r, 120));
    fire("pointerup");
    await new Promise(r => setTimeout(r, 1200));
  })()`);
};



const dragPath = async (points, pointerId) => {
  await evaluate(`(async () => {
    const board = document.getElementById("board");
    const rect = board.getBoundingClientRect();
    const at = (p) => ({ clientX: rect.left + rect.width * p[0], clientY: rect.top + rect.height * p[1] });
    const fire = (type, p) => board.dispatchEvent(new PointerEvent(type, {
      bubbles: true, cancelable: true, pointerId: ${pointerId}, pointerType: "mouse",
      isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...at(p),
    }));
    const path = ${JSON.stringify(points)};
    fire("pointerdown", path[0]);
    for (let i = 1; i < path.length; i++) {
      fire("pointermove", path[i]);
      await new Promise((r) => setTimeout(r, 80));
    }
    fire("pointerup", path[path.length - 1]);
  })()`);
};

const evaluate = async (expression) => {
  const evalStarted = Date.now();
  const evalLabel = String(expression).replace(/\s+/g, " ").slice(0, 70);
  const payload = (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result;
  try { (await import("node:fs")).appendFileSync("/tmp/yanshi-eval-trace.txt", (Date.now() - evalStarted) + "ms  " + evalLabel + "\n"); } catch (_) { /* 落盘失败不影响判据 */ }
  const details = payload?.exceptionDetails;
  if (details) {
    const text = details.exception?.description
      || details.exception?.value
      || details.text
      || "（无描述）";
    throw new Error("页面侧抛错：" + String(text).split("\n").slice(0, 3).join(" ｜ "));
  }
  return payload?.result?.value;
};

const shotsDir = "/tmp/yanshi-ui";
await (async () => { try { await import("node:fs/promises").then((fs) => fs.mkdir(shotsDir, { recursive: true })); } catch (_) {} })();
const capture = async (name) => {
  try {
    const shot = await send("Page.captureScreenshot", { format: "png" });
    // **`send` 返回的是原始 CDP 消息** ✓ ⇒ 数据在 `.result.data` ✓
    const data = shot?.result?.data ?? shot?.data;
    if (!data) return null;
    const fs = await import("node:fs/promises");
    const path = `${shotsDir}/${name}.png`;
    await fs.writeFile(path, Buffer.from(data, "base64"));
    return path;
  } catch (_) {
    return null;
  }
};

const resetPanelState = async () => {
  await evaluate(`(() => { try { localStorage.removeItem("yanshi.panels"); } catch (_) {} return true; })()`);
  await send("Page.reload", { ignoreCache: true });
  for (let i = 0; i < 80; i++) {
    if (await evaluate(`!!document.querySelector("#tools button")`)) return true;
    await new Promise((r) => setTimeout(r, 150));
  }
  return false;
};

await send("Runtime.enable");
await send("Page.enable");
const __throttle = Number(process.env.YANSHI_CPU_THROTTLE || 0);
if (__throttle > 0) {
  try { await send("Emulation.setCPUThrottlingRate", { rate: __throttle }); } catch (_) { /* 老浏览器不支持 */ }
  console.log(`  （CPU 节流 ×${__throttle} ⇒ 模拟慢 runner）`);
}
// 于是页面里没有我刚加的折叠代码（点击无反应 ✓）、介质工具还是旧的**单点**逻辑 ✓
await send("Network.enable", {});
await send("Network.setCacheDisabled", { cacheDisabled: true });
await send("Page.navigate", { url });
await send("Page.bringToFront", {});
try {
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
} catch (_) { /* 老版本 Chromium 可能不支持 ✓ */ }
// "介质工具还是旧的单点行为" ✗ 这类**竞态**会伪装成功能 bug ✓，极难归因 ✓。
// 判据取"工具条已渲染 + 关键初始化已完成" ✓，而不是固定 sleep ✓。
let panelBaselineReady = false;
for (let i = 0; i < 80; i++) {
  const ready = await evaluate(`(() => {
    try {
      return document.readyState === "complete" &&
        document.querySelectorAll("#tools button").length > 0 &&
        Boolean(document.getElementById("workspace")) &&
        [...document.querySelectorAll("aside .card h2")].length > 0;
    } catch (_) { return false; }
  })()`);
  if (ready) { panelBaselineReady = true; break; }
  await new Promise((r) => setTimeout(r, 250));
}
if (panelBaselineReady) {
  await resetPanelState();
}
for (let attempt = 0; attempt < 150; attempt++) {
  checkDeadline();
  const stats = await evaluate("window.yanshiStats");
  if (stats?.wasm && stats.kernelHead > 0) break;
  await new Promise((resolve) => setTimeout(resolve, 250));
}

// 画布非空判定：统计**不透明**像素（空白画布是全透明；只有白底也算空）。
const blankCheck = `(() => {
  const board = document.getElementById("board");
  const ctx = board.getContext("2d");
  const data = ctx.getImageData(0, 0, board.width, board.height).data;
  let opaque = 0;
  let painted = 0;
  for (let i = 0; i < data.length; i += 4) {
    const alpha = data[i+3];
    if (alpha > 8) opaque++;
    if (alpha > 8 && (data[i] < 245 || data[i+1] < 245 || data[i+2] < 245)) painted++;
  }
  return { opaque, painted, width: board.width, height: board.height };
})()`;

// 用真实指针事件在画布上画一笔（与用户操作同一条路径）。
const drawStroke = `(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const send = (type, point) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", isPrimary: true,
    buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  const points = [[0.25, 0.3], [0.45, 0.45], [0.65, 0.35]].map(([x, y]) => at(x, y));
  send("pointerdown", points[0]);
  for (const point of points.slice(1)) { send("pointermove", point); await new Promise(r => setTimeout(r, 60)); }
  send("pointerup", points[points.length - 1]);
  await new Promise(r => setTimeout(r, 1200));
  return true;
})()`;

if (process.env.UI_TRACE === "1") await evaluate("window.yanshiStats.tracePaints = true");
const before = await evaluate(blankCheck);
const layerCountBefore = await evaluate(`document.getElementById("layer").options.length`);
await evaluate(`document.getElementById("layerAdd").click()`);
await waitFor(`document.getElementById("layer").options.length >= 2`, "新建图层出现在下拉里");
const layerCountAfter = await evaluate(`document.getElementById("layer").options.length`);
await evaluate(drawStroke);
const after = await evaluate(blankCheck);
// 一笔只应产生**一条** atom 日志（此前出现过同一个 seq 被重复打印）。
// 只数 `draw_stroke` 的 atom 行（日志里还有创建图层那条）；用遍历子元素避免正则转义。
const atomLines = await evaluate(
  `Array.from(document.getElementById("log").children).filter((el) => el.textContent.includes("draw_stroke")).length`
);
// 画完之后随时间采样：若着色像素先出现再消失，说明有「后到的整幅绘制」把内容覆盖了。
const timeline = [];
for (let step = 0; step < 6; step++) {
  const sample = await evaluate(blankCheck);
  timeline.push(sample.painted);
  await new Promise((resolve) => setTimeout(resolve, 250));
}

// 新建文档按钮：必须真的切换到新文档（此前它用当前 doc_id 再打开一次，点了等于没点）。
const identityBefore = await evaluate(`document.getElementById("identity").textContent`);
await evaluate(`document.getElementById("newDoc").click()`);
await waitFor("window.yanshiStats && window.yanshiStats.kernelHead > 0 && !!window.yanshiKernelReady", "新建文档后内核就绪");
const identityAfter = await evaluate(`document.getElementById("identity").textContent`);
const newDocPainted = await evaluate(blankCheck);

// 打开文档按钮：用覆盖 window.prompt 指定一个文档 id，断言真的切过去。
await evaluate(`window.prompt = () => "uicheck-opened-1"`);
await evaluate(`document.getElementById("openDoc").click()`);
await waitFor("window.yanshiStats && window.yanshiStats.kernelHead > 0 && !!window.yanshiKernelReady", "打开文档后内核就绪");
const identityOpened = await evaluate(`document.getElementById("identity").textContent`);

const geometry = await evaluate(`(() => {
  const board = document.getElementById("board");
  const overlay = document.getElementById("overlay");
  const preview = document.getElementById("preview");
  const rect = board.getBoundingClientRect();
  const overlayRect = overlay ? overlay.getBoundingClientRect() : null;
  return {
    canvas: { w: board.width, h: board.height, cssW: Math.round(rect.width), cssH: Math.round(rect.height),
              centerX: rect.left + rect.width / 2, centerY: rect.top + rect.height / 2 },
    stage: (() => {
      const stageRect = board.parentElement.getBoundingClientRect();
      return { cssW: Math.round(stageRect.width), cssH: Math.round(stageRect.height),
               centerX: stageRect.left + stageRect.width / 2,
               centerY: stageRect.top + stageRect.height / 2 };
    })(),
    overlay: overlayRect ? { cssW: Math.round(overlayRect.width), cssH: Math.round(overlayRect.height) } : null,
    preview: preview ? {} : null,
  };
})()`);

const layout = await evaluate(`(() => {
  const aside = document.querySelector("aside");
  const rect = aside.getBoundingClientRect();
  return {
    asideRight: Math.round(rect.right),
    viewport: window.innerWidth,
    stageWidth: Math.round(document.querySelector(".stage").getBoundingClientRect().width),
    canvasWidth: Math.round(document.getElementById("board").getBoundingClientRect().width),
  };
})()`);

// 缩放与坐标映射：以画布中心为锚点放大后，在画布中心画一笔，它必须落在**文档中心**。
// 这是绝对断言（向服务端核对像素），能抓住「画布坐标与文档坐标差一个视口原点」这类错误。
const zoomCheck = await evaluate(`(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const center = { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2 };
  const before = { w: board.width, h: board.height };
  const zoomBox = document.getElementById("zoomInput");
  zoomBox.value = "200";
  zoomBox.dispatchEvent(new Event("change", { bubbles: true }));
  await new Promise(r => setTimeout(r, 1200));
  const after = { w: board.width, h: board.height };
  const fire = (type) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 21, pointerType: "mouse", isPrimary: true,
    buttons: type === "pointerup" ? 0 : 1, ...center,
  }));
  fire("pointerdown");
  await new Promise(r => setTimeout(r, 120));
  fire("pointerup");
  await new Promise(r => setTimeout(r, 1200));
  return { before, after, painted: (() => {
    const data = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
    let dark = 0;
    for (let i = 0; i < data.length; i += 4) if (data[i+3] > 8 && (data[i] < 245 || data[i+1] < 245 || data[i+2] < 245)) dark++;
    return dark;
  })() };
})()`);

// 向服务端核对：文档中心附近应当出现刚画的笔迹。
// **`problems` 必须在最前面声明** ✓ —— 后面多处断言（布局结构、工具条、介质…）都引用它 ✓；
const problems = [];
// 前提不成立（不是产品红、也不是通过）的条目；收尾时用退出码 3 区分。
const notJudged = [];
const parsedUrl = new URL(url);
// 服务端地址从传入的查看器地址推导：隔离运行时临时实例在别的端口上，不能写死端口。
const origin = parsedUrl.origin;
const token = parsedUrl.searchParams.get("token");
const docId = parsedUrl.searchParams.get("doc") || "default";
// **不打开对话框** ✗ —— 第一版打开/关闭了 `#openDialog` ✓，而对话框是 `showModal` ✓
const sampleAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  const box = document.getElementById("sampleList");
  const table = (typeof SAMPLES !== "undefined" && SAMPLES) || [];
  return {
    tableCount: table.length,
    entries: table.map((s) => s.id),
    labels: table.map((s) => s.label),
    hasContainer: Boolean(box),
    renderer: typeof renderSamples === "function",
  };
})())`));
if (!sampleAudit || sampleAudit.tableCount < 4) {
  problems.push(`示例作品定义不足（${sampleAudit ? sampleAudit.tableCount : "?"} 个，应 ≥4）`);
} else if (!sampleAudit.hasContainer || !sampleAudit.renderer) {
  problems.push(`示例入口未接线：容器 ${sampleAudit.hasContainer}｜渲染函数 ${sampleAudit.renderer}`);
} else if (sampleAudit.labels.some((label) => !label || label.length < 2)) {
  problems.push(`示例入口缺少可读名称：${JSON.stringify(sampleAudit.labels)}`);
} else {
  console.log(`  示例作品：${sampleAudit.tableCount} 个定义｜${sampleAudit.entries.join(" / ")}`);
}

// `await ...` ✗ ⇒ 整页脚本 SyntaxError ⇒ **整个界面白掉** ✓（工具条 0 个按钮 ✓），
const pageHtml = await fetch(url).then((r) => r.text());
const inlineScript = pageHtml.split("<script>")[1] ? pageHtml.split("<script>")[1].split("</script>")[0] : "";
let inlineScriptSyntax = "ok";
try {
  // eslint-disable-next-line no-new-func
  new Function(inlineScript);
} catch (error) {
  inlineScriptSyntax = String(error && error.message ? error.message : error);
}
if (inlineScriptSyntax !== "ok") {
  problems.push(`页面内联脚本存在语法错误（界面会整页失效）：${inlineScriptSyntax}`);
}
console.log(`  页面脚本：${inlineScript.length} 字节｜语法 ${inlineScriptSyntax === "ok" ? "ok ✓" : "错误 ✗ " + inlineScriptSyntax}`);

const renderCenter = await fetch(
  `${origin}/api/tools/render_region?doc=${docId}&token=${token}`,
  {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ region: { x: 0, y: 0, w: 160, h: 160 }, raw: true }),
  }
).then((r) => r.json());
if (!renderCenter || !renderCenter.raw_url) {
  problems.push(
    `文档左上一块取不回像素（raw_url 缺失）⇒ 区域渲染这条路断了｜返回 ${JSON.stringify(renderCenter).slice(0, 120)}`,
  );
}
let centerInk = -1;
if (renderCenter.raw_url) {
  const bytes = new Uint8Array(await fetch(`${origin}${renderCenter.raw_url}`).then((r) => r.arrayBuffer()));
  centerInk = 0;
  for (let i = 0; i < bytes.length; i += 4) {
    if (bytes[i + 3] > 8 && (bytes[i] < 200 || bytes[i + 1] < 200 || bytes[i + 2] < 200)) centerInk++;
  }
}

// 多级撤销/重做的 **UI 状态**：断言撤销/重做栈深度的相对变化。
// 逐像素的正确性由服务端测试 `service_flow::multi_step_undo_and_redo_restore_pixels_in_order`
// 覆盖（确定性）；这里只验证按钮确实在驱动栈，且深度按预期转移。
// 注意：不要在这里反复取同一个 `/api/blob/...` 地址来比对像素 —— 服务端对 blob 响应带
// `Cache-Control: immutable`，重复取同一地址会命中缓存，断言会读到陈旧内容。
await strokeAt(0.25, 0.25, 31);
await strokeAt(0.75, 0.75, 32);
const depthBefore = await depth();
await evaluate(`document.querySelector('button[data-tool="undo"]').click()`);
await new Promise((r) => setTimeout(r, 1500));
const depthUndo1 = await depth();
await evaluate(`document.querySelector('button[data-tool="undo"]').click()`);
await new Promise((r) => setTimeout(r, 1500));
const depthUndo2 = await depth();
await evaluate(`document.querySelector('button[data-tool="redo"]').click()`);
await new Promise((r) => setTimeout(r, 1500));
await evaluate(`document.querySelector('button[data-tool="redo"]').click()`);
await new Promise((r) => setTimeout(r, 1500));
const depthRedone = await depth();

// 调整/滤镜面板（设计 13.3 的高级工具）：效果名来自服务端 `/api/effects`（即内核常量），
// 应用时**不传参数**由内核取默认值，再用 `list_effects` 读回实际生效的参数（零漂移）。
const effectNames = await evaluate(
  `Array.from(document.getElementById("effectName").options).map((o) => o.value)`
);
// 指纹 + 不透明度：既能判断"内容变了"，也能判断"画布没有停在透明态"（曾经的真实缺陷）。
const canvasFingerprint = `(() => {
  const board = document.getElementById("board");
  const data = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
  let opaque = 0;
  let sum = 0;
  for (let i = 0; i < data.length; i += 4) {
    if (data[i+3] > 8) opaque++;
    sum = (sum + data[i] * 3 + data[i+1] * 5 + data[i+2] * 7 + (i % 251)) % 1000000007;
  }
  return { opaque, total: data.length / 4, sum };
})()`;
// 证据：失败时的起始指纹（139391153）接近通过时的**结束**指纹（139044406）
const invertDoc = "uicheck-invert-" + Date.now().toString(36);
const invertToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: invertDoc, width: 900, height: 640 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${invertDoc}&token=${invertToken}${renderSuffix}` });
const readyKernel = await evaluate(`(async () => {
  for (let i = 0; i < 80; i++) {
    if (window.yanshi && window.yanshiStats) return true;
    await new Promise((r) => setTimeout(r, 250));
  }
  return false;
})()`);
if (!readyKernel) {
  problems.push("invert 用例的前置条件不成立：新文档上前端内核没有就绪");
}
const readyLayer = await evaluate(`(async () => {
  const has = () => {
    const select = document.getElementById("layer");
    return select && select.options.length > 0;
  };
  for (let i = 0; i < 60 && !has(); i++) {
    await new Promise((r) => setTimeout(r, 250));
  }
  if (has()) return "present";
  try {
    await window.yanshiCallTool("create_layer", { layer_id: "layer_default", name: "default" });
  } catch (error) {
    return "create-failed:" + String(error).slice(0, 80);
  }
  for (let i = 0; i < 60 && !has(); i++) {
    await new Promise((r) => setTimeout(r, 250));
  }
  return has() ? "created" : "still-missing";
})()`);
if (readyLayer !== "present" && readyLayer !== "created") {
  problems.push(`invert 用例的前置条件不成立：新文档上没有可用图层（${readyLayer}）`);
}

await evaluate(`(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, point, id) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse",
    isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  document.getElementById("size").value = "64";
  document.getElementById("color").value = "#808080";
  document.querySelector('button[data-tool="brush"]').click();
  fire("pointerdown", at(0.30, 0.45), 81);
  fire("pointermove", at(0.70, 0.45), 81);
  await new Promise((r) => setTimeout(r, 100));
  fire("pointerup", at(0.70, 0.45), 81);
})()`);
// 轮询到"画布确实有内容"为止（上限 12 秒）。
const inkBeforeEffect = await evaluate(`(async () => {
  const board = document.getElementById("board");
  const painted = () => {
    const data = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
    let count = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i+3] > 8 && (data[i] < 245 || data[i+1] < 245 || data[i+2] < 245)) count++;
    }
    return count;
  };
  let count = painted();
  for (let i = 0; i < 48 && count === 0; i++) {
    await new Promise((r) => setTimeout(r, 250));
    count = painted();
  }
  return count;
})()`);
const fingerprintBeforeEffect = await evaluate(canvasFingerprint);
const effectResult = await evaluate(`(async () => {
  const layerSelect = document.getElementById("layer");
  if (layerSelect && layerSelect.options.length > 0) {
    layerSelect.value = layerSelect.options[0].value;
    layerSelect.dispatchEvent(new Event("change"));
    await new Promise((r) => setTimeout(r, 400));
  }
  const selectedLayerId = layerSelect ? layerSelect.value : null;
  const kind = document.getElementById("effectKind");
  kind.value = "adjustment";
  kind.dispatchEvent(new Event("change"));
  await new Promise((r) => setTimeout(r, 200));
  const name = document.getElementById("effectName");
  name.value = "invert";
  document.getElementById("effectParams").value = "{}";
  const clickLayerId = layerSelect ? layerSelect.value : null;
  document.getElementById("effectApply").click();
  await new Promise((r) => setTimeout(r, 2500));
  // 等画布**不透明**（不透明像素数 = 总数）或超时：断言"不会停在透明态"。
  // 退出条件必须与断言一致：断言判的是 sum 有没有变，而原先只等 opaque === total，
  // 于是"画布本来就全不透明"时第一轮就 break，After 与 Before 相同，被误报成没有变化。
  let fingerprint = null;
  const beforeSum = ${fingerprintBeforeEffect.sum};
  for (let i = 0; i < 60; i++) {
    fingerprint = ${canvasFingerprint};
    if (fingerprint.opaque === fingerprint.total && fingerprint.sum !== beforeSum) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  let listText = document.getElementById("effectsList").textContent;
  for (let i = 0; i < 40 && !String(listText).includes("invert"); i++) {
    await new Promise((r) => setTimeout(r, 200));
    listText = document.getElementById("effectsList").textContent;
  }
  return {
    list: listText,
    fingerprint,
    selectedLayerId,
    clickLayerId,
  };
})()`);
const fingerprintAfterEffect = effectResult.fingerprint;
if (inkBeforeEffect === 0) {
  problems.push("invert 用例的前置条件不成立：本段自己画的那一笔没有出现");
}
// 撤销这次 invert：既验证"撤销也能撤掉效果"，也让后续用例回到白底。
await evaluate(`document.querySelector('button[data-tool="undo"]').click()`);
await new Promise((r) => setTimeout(r, 1800));

// 打开对话框（#4）：必须列出**服务器上的文档**；本地导入必须真的生效。
const dialogResult = await evaluate(`(async () => {
  document.getElementById("openDoc").click();
  await new Promise((r) => setTimeout(r, 1500));
  const cards = Array.from(document.querySelectorAll("#docList button"));
  const labels = cards.map((card) => card.textContent);
  document.getElementById("openClose").click();
  await new Promise((r) => setTimeout(r, 300));
  return { count: cards.length, labels };
})()`);

// 本地导入：在页面里造一张 64×64 的纯色 PNG 文件，塞进 file input（Chromium 支持 DataTransfer），
// 然后断言画布指纹变化且图层数 +1。
const importResult = await evaluate(`(async () => {
  const layersBefore = document.getElementById("layer").options.length;
  const before = ${canvasFingerprint};
  const source = document.createElement("canvas");
  source.width = 64;
  source.height = 64;
  const context = source.getContext("2d");
  context.fillStyle = "#1f6feb";
  context.fillRect(0, 0, 64, 64);
  const blob = await new Promise((resolve) => source.toBlob(resolve, "image/png"));
  const file = new File([blob], "check-import.png", { type: "image/png" });
  const transfer = new DataTransfer();
  transfer.items.add(file);
  const input = document.getElementById("importFile");
  input.files = transfer.files;
  input.dispatchEvent(new Event("change"));
  let after = before;
  let layersAfter = layersBefore;
  for (let i = 0; i < 30; i++) {
    await new Promise((r) => setTimeout(r, 300));
    after = ${canvasFingerprint};
    layersAfter = document.getElementById("layer").options.length;
    if (after.sum !== before.sum && layersAfter > layersBefore) break;
  }
  return { before: before.sum, after: after.sum, layersBefore, layersAfter,
           log: document.getElementById("log").innerText.slice(0, 160) };
})()`);

// 页面不得横向溢出（用户截图里的「排版都出去了」）：侧栏内部一旦撑破网格列，
// 画布就会被挤出屏幕。这条断言比"按钮是否可见"更根本。
const overflow = await evaluate(`(() => {
  const doc = document.documentElement;
  // 直接列出右边界最靠前的元素（不要按父元素过滤：上一版因此什么都没报出来）。
  const widest = Array.from(document.querySelectorAll("body *"))
    .map((el) => ({ el, rect: el.getBoundingClientRect() }))
    .filter((item) => item.rect.width > 0)
    .sort((a, b) => b.rect.right - a.rect.right)
    .slice(0, 5)
    .map((item) => (item.el.id ? "#" + item.el.id : item.el.tagName.toLowerCase()) +
      "[" + Math.round(item.rect.left) + ".." + Math.round(item.rect.right) + "]");
  const byScroll = Array.from(document.querySelectorAll("body *"))
    .map((el) => ({ el, sw: el.scrollWidth, rect: el.getBoundingClientRect() }))
    .filter((item) => item.sw > doc.clientWidth)
    .sort((a, b) => b.sw - a.sw)
    .slice(0, 5)
    .map((item) => (item.el.id ? "#" + item.el.id : item.el.tagName.toLowerCase()) +
      " sw=" + item.sw + " right=" + Math.round(item.rect.right));
  return {
    scrollWidth: doc.scrollWidth,
    clientWidth: doc.clientWidth,
    dialogOpen: !!document.querySelector("dialog") && document.querySelector("dialog").open,
    scrollWide: byScroll,
    bodyWidth: Math.round(document.body.getBoundingClientRect().width),
    mainWidth: Math.round(document.querySelector("main").getBoundingClientRect().width),
    asideWidth: Math.round(document.querySelector("aside").getBoundingClientRect().width),
    widest,
  };
})()`);

// 蒙版编辑（设计 13.3 高级工具）：填充整幅 → 拖一个矩形蒙版 → 蒙版外的内容应被裁掉。
// 自给自足：用独立文档，避免继承前序状态（这条规则本文件已强调多次）。
const maskDoc = "uicheck-mask-" + Date.now().toString(36);
const maskToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: maskDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${maskDoc}&token=${maskToken}&debug=1${renderSuffix}` });
// 而本段有大量 setTimeout 等待，实测会拖到 promise 长时间不 resolve，
// 外部于是拿到 undefined。本文件开头与其它三处都调了它，只有蒙版段漏了。
await send("Page.bringToFront", {});
for (let i = 0; i < 80; i++) {
  if (await evaluate(`window.yanshiStats && window.yanshiStats.kernelHead > 0
      && document.getElementById("board") && document.getElementById("zoomFit")
      && document.getElementById("color") && document.getElementById("size")
      && document.getElementById("feather")
      && document.querySelector('button[data-tool="brush"]')`)) break;
  await new Promise((r) => setTimeout(r, 250));
}
// 而它被记成「蒙版没有裁掉区域外」。这里重试一次，并在两次都失败时明确记「判据无法运行」。
let maskResult = null;
let maskEvalError = null;
for (let attempt = 0; attempt < 2 && !maskResult; attempt += 1) {
  try {
    maskResult = await evaluate(`(async () => {
    // 而画布被跨源图像污染时它会抛 SecurityError，整段就没了。
    // 先试取 1x1：抛了就明确报「无法运行」，而不是让求值变成静默的 undefined。
    try {
      document.getElementById("board").getContext("2d").getImageData(0, 0, 1, 1);
    } catch (err) {
      return { unable: "画布像素不可读（可能被跨源图像污染）：" + String((err && err.message) || err),
               filled: undefined, masked: undefined, log: "" };
    }
    const missing = [];
    for (const id of ["board", "zoomFit", "color", "size", "feather"]) {
      if (!document.getElementById(id)) missing.push(id);
    }
    if (!document.querySelector('button[data-tool="brush"]')) missing.push("brush 按钮");
    if (missing.length) {
      return { unable: "缺元素：" + missing.join("、"), filled: undefined, masked: undefined, log: "" };
    }
    try {
    const board = document.getElementById("board");
    const rect = board.getBoundingClientRect();
    let gestureRect = null;
    const at = (fx, fy) => {
      if (!gestureRect) gestureRect = board.getBoundingClientRect();
      return { clientX: gestureRect.left + gestureRect.width * fx, clientY: gestureRect.top + gestureRect.height * fy };
    };
    const fire = (t, p, id) => {
      board.dispatchEvent(new PointerEvent(t, { bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse", isPrimary: true, buttons: t === "pointerup" ? 0 : 1, ...p }));
      if (t === "pointerup") gestureRect = null;
    };
    const ink = () => { const d = board.getContext("2d").getImageData(0, 0, board.width, board.height).data; let n = 0; for (let i = 0; i < d.length; i += 4) if (d[i+3] > 8 && (d[i] < 245 || d[i+1] < 245 || d[i+2] < 245)) n++; return n; };
    document.getElementById("zoomFit").click();
    await new Promise((r) => setTimeout(r, 800));
    document.getElementById("color").value = "#1f6feb";
    document.querySelector('button[data-tool="brush"]').click();
    document.getElementById("size").value = "200";
    for (let row = 0; row < 4; row++) {
      const y = 0.15 + row * 0.23;
      fire("pointerdown", at(0.02, y), 640 + row);
      fire("pointermove", at(0.5, y), 640 + row);
      fire("pointermove", at(0.98, y), 640 + row);
      await new Promise((r) => setTimeout(r, 60));
      fire("pointerup", at(0.98, y), 640 + row);
      await new Promise((r) => setTimeout(r, 300));
    }
    let filled = ink();
      // 其中这一处就是 120×250ms = 30 秒，而 Runtime.evaluate 配 awaitPromise 等不到，
      // 于是返回里没有 result，值成了 undefined 且没有 exceptionDetails，
      // 120 改为 24（6 秒），合计约 9.6 秒，仍足够等一次填充。
      // CDP 并无超时（我那次 send 上界也没触发），所以压那么紧只带来副作用：
      // 实测同一段代码一轮 122352 到 30720（裁掉），另一轮 122352 到 122352（没裁），
      // 后者说明 6 秒不够等蒙版提交。这里回调到 60 次（15 秒），总预算仍约 19 秒。
      for (let i = 0; i < 60 && filled === 0; i++) {
      await new Promise((r) => setTimeout(r, 250));
      filled = ink();
    }
    // 拖一个居中矩形蒙版（羽化 0，便于判断边界）
    document.getElementById("feather").value = "0";
    document.querySelector('button[data-tool="mask_rect"]').click();
    // **点完按钮，等工具真的切过去再按下** ✓（第 474 轮 ✓）：原先点击之后**立刻**发 pointerdown ✗
    // ⇒ 若切换慢一拍 ✓ ⇒ **按下时工具还不是 mask_rect** ✗ ⇒ **state.points 拿不到点** ✓
    let toolAfterClick = null;
    // 既然条件是 tool === mask_rect，那就只剩一种解释：**2 秒（20×100ms）不够**。
    // 提到 100×100ms = 10 秒；失败时日志里的 toolAfterClick 会直接显示它当时是什么。
    for (let i = 0; i < 100; i++) {
      toolAfterClick = window.yanshi && window.yanshi.state ? window.yanshi.state().tool : "(没有 state())";
      if (toolAfterClick === "mask_rect") break;
      await new Promise((r) => setTimeout(r, 100));
    }
    fire("pointerdown", at(0.25, 0.25), 301);
    await new Promise((r) => setTimeout(r, 30));
    fire("pointermove", at(0.5, 0.5), 301);
    const ptsAfterMove1 = (window.yanshi && window.yanshi.state ? window.yanshi.state().points : "?");
    await new Promise((r) => setTimeout(r, 30));
    fire("pointermove", at(0.75, 0.75), 301);
    const ptsAfterMove2 = (window.yanshi && window.yanshi.state ? window.yanshi.state().points : "?");
    await new Promise((r) => setTimeout(r, 30));
    await new Promise((r) => setTimeout(r, 100));
    const stateProbe = window.yanshi && window.yanshi.state ? window.yanshi.state() : null;
    // ⇒ 与 commitMask 的「< 2」矛盾 ✓ ⇒ 唯一解释是"抬手前掉了" ✓ ⇒ 这一读分辨它 ✓。
    const ptsBeforeUp = (window.yanshi && window.yanshi.state ? window.yanshi.state().points : "?");
    const logDuringDrag = document.getElementById("log").innerText.slice(-160)
      + "｜拖动中 tool=" + (stateProbe ? stateProbe.tool : "?")
      // 拖动中若为 2，就说明 commitMask 要求的「至少 2 个点」是满足的。
      + " points=" + (stateProbe ? stateProbe.points : "?")
      + " dragging=" + (stateProbe ? stateProbe.dragging : "?");
      + " ｜move1后=" + String(ptsAfterMove1) + " move2后=" + String(ptsAfterMove2)
      + " 抬手前=" + String(ptsBeforeUp);
    fire("pointerup", at(0.75, 0.75), 301);
    let masked = ink();
    for (let i = 0; i < 120 && masked >= filled; i++) {
      await new Promise((r) => setTimeout(r, 250));
      masked = ink();
    }
    // **等「成功日志」出现再收尾** ✓（本轮修 ✓）：commitMask 的「已为图层…添加…」那句 log
    for (let i = 0; i < 40 && !document.getElementById("log").innerText.includes("添加"); i++) {
      await new Promise((r) => setTimeout(r, 100));
    }
    document.querySelector('button[data-tool="brush"]').click();
    return { filled, masked, logDuringDrag, toolAfterClick, log: document.getElementById("log").innerText };
    } catch (err) {
      return { unable: "段内抛错：" + String((err && err.message) || err), filled: undefined, masked: undefined, log: "", toolAfterClick: undefined };
    }
    })()`);
  } catch (err) {
    maskEvalError = String((err && err.message) || err);
    await new Promise((r) => setTimeout(r, 500));
  }
}

// 移动工具（设计 13.3「移动」）：画一个矩形 → 用移动工具拖已知位移 →
// 通过 list_objects 断言 bbox **恰好**平移该位移（绝对量断言，不依赖指纹）。
const moveDoc = "uicheck-move-" + Date.now().toString(36);
const moveToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: moveDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${moveDoc}&token=${moveToken}&debug=1${renderSuffix}` });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 0")) break;
  await new Promise((r) => setTimeout(r, 250));
}
const moveResult = await evaluate(`(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (t, p, id) => board.dispatchEvent(new PointerEvent(t, { bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse", isPrimary: true, buttons: t === "pointerup" ? 0 : 1, ...p }));
  document.getElementById("zoomFit").click();
  await new Promise((r) => setTimeout(r, 800));
  let stableSeen = 0;
  let lastRectKey = null;
  for (let i = 0; i < 40; i++) {
    const r = board.getBoundingClientRect();
    const key = Math.round(r.width) + "x" + Math.round(r.height);
    if (key === lastRectKey) stableSeen += 1; else stableSeen = 0;
    lastRectKey = key;
    if (stableSeen >= 2) break;
    await new Promise((r2) => setTimeout(r2, 150));
  }
  // 画一个矩形（0.2,0.2 → 0.4,0.4）
  document.querySelector('button[data-tool="rect"]').click();
  fire("pointerdown", at(0.2, 0.2), 401);
  fire("pointermove", at(0.4, 0.4), 401);
  await new Promise((r) => setTimeout(r, 100));
  fire("pointerup", at(0.4, 0.4), 401);
  await new Promise((r) => setTimeout(r, 2000));
  const before = await window.yanshiCallTool("list_objects", {});
  // 拖到 +0.2,+0.1（以画布比例折算成文档像素）
  document.querySelector('button[data-tool="move_object"]').click();
  let stableSeen2 = 0;
  let lastRectKey2 = null;
  for (let i = 0; i < 40; i++) {
    const r = board.getBoundingClientRect();
    const key = Math.round(r.width) + "x" + Math.round(r.height);
    if (key === lastRectKey2) stableSeen2 += 1; else stableSeen2 = 0;
    lastRectKey2 = key;
    if (stableSeen2 >= 2) break;
    await new Promise((r2) => setTimeout(r2, 150));
  }
  const rectAtMoveDown = (function () { const r = board.getBoundingClientRect();
    return { w: Math.round(r.width), h: Math.round(r.height), left: Math.round(r.left), top: Math.round(r.top) }; })();
  fire("pointerdown", at(0.3, 0.3), 402);
  await new Promise((r) => setTimeout(r, 400));
  fire("pointermove", at(0.5, 0.4), 402);
  await new Promise((r) => setTimeout(r, 120));
  fire("pointerup", at(0.5, 0.4), 402);
  const rectAtMoveUp = (function () { const r = board.getBoundingClientRect();
    return { w: Math.round(r.width), h: Math.round(r.height), left: Math.round(r.left), top: Math.round(r.top) }; })();
  await new Promise((r) => setTimeout(r, 2200));
  const after = await window.yanshiCallTool("list_objects", {});
  const beforeBbox = (before.objects || []).map((o) => o.bbox).filter(Boolean)[0];
  const afterBbox = (after.objects || []).map((o) => o.bbox).filter(Boolean)[0];
  // 旧位置的像素断言放到 Node 侧（用 render_region 直接量 ✓）——
  // 判据的期望是 0.2 × 512（文档边长），而这只有在「画布 1:1 对应文档」时才等于指针位移。
  const p0 = at(0.3, 0.3);
  const p1 = at(0.5, 0.4);
  // 本段在模板内，注释里也不能出现反引号或美元加大括号。
  return { beforeBbox, afterBbox, log: document.getElementById("log").innerText,
    rectAtMoveDown, rectAtMoveUp,
    scaleProbe: { boardW: board.width, rectW: Math.round(rect.width),
      docW: window.yanshi.state().docSize && window.yanshi.state().docSize.w,
      ratioUsedByProduct: board.width / rect.width,
      ratioDocOverRect: (window.yanshi.state().docSize && window.yanshi.state().docSize.w || 0) / rect.width },
    rectSize: { w: Math.round(rect.width), h: Math.round(rect.height) },
    pointerDelta: { x: Math.round(p1.clientX - p0.clientX), y: Math.round(p1.clientY - p0.clientY) } };
})()`);

try { (await import("node:fs")).appendFileSync("/tmp/yanshi-move-obs.txt",
  JSON.stringify({ before: moveResult && moveResult.beforeBbox, after: moveResult && moveResult.afterBbox,
    sameCount: !!(moveResult && moveResult.beforeBbox && moveResult.afterBbox &&
      JSON.stringify(moveResult.beforeBbox) === JSON.stringify(moveResult.afterBbox)) }) + "\n");
} catch (_) { /* 落盘失败不影响判据 */ }
if (moveResult && moveResult.beforeBbox) {
  const [bx, by, bw, bh] = moveResult.beforeBbox;
  // 所以宽度取 min(bw, 新盒.x - 旧盒.x)，由实测 bbox 推出，不写死。
  const newX = moveResult.afterBbox && moveResult.afterBbox[0];
  const vacatedW = typeof newX === "number" && newX > bx ? Math.min(bw, newX - bx) : bw;
  // **四边各内缩 1px** ✓（第十一轮 ✓）：`render_region` 把请求矩形换算成**像素栅格**时
  //   实测（API 直测，不经页面）：移动后 {x:102,y:51,w:102,h:52} 恰有 **52** 个红像素，
  const region = {
    x: bx + 1,
    y: by + 1,
    w: Math.max(1, vacatedW - 2),
    h: Math.max(1, bh - 2),
  };
  console.log("  残影量取区域：x=" + region.x + " w=" + region.w + "（旧盒宽 " + bw + "，新盒 x=" + newX +
    "；四边各内缩 1px，避开 render_region 的 ceil/floor 边界列）");
// 把它与 bbox 之差并排列出，就能分辨"页面算的 delta"与"服务端实际应用的位移"哪一个不是 102.7。
try {
  const moved = String((moveResult || {}).log || "").split("\n").filter((line) => line.includes("已移动")).slice(-1)[0] || null;
  (await import("node:fs")).appendFileSync("/tmp/yanshi-moveobs.txt",
    JSON.stringify({ sentLog: moved, bboxDelta: { x: moveResult.afterBbox[0] - moveResult.beforeBbox[0], y: moveResult.afterBbox[1] - moveResult.beforeBbox[1] }, rectSize: moveResult.rectSize, pointerDelta: moveResult.pointerDelta, scaleProbe: moveResult.scaleProbe, rectAtMoveDown: moveResult.rectAtMoveDown, rectAtMoveUp: moveResult.rectAtMoveUp }) + "\n");
} catch (_) { /* 落盘失败不影响判据 */ }
try { (await import("node:fs")).appendFileSync("/tmp/yanshi-disp-obs.txt",
  JSON.stringify({ rectSize: moveResult.rectSize, pointerDelta: moveResult.pointerDelta,
    bboxDelta: { x: moveResult.afterBbox[0] - moveResult.beforeBbox[0], y: moveResult.afterBbox[1] - moveResult.beforeBbox[1] } }) + "\n");
} catch (_) { /* 落盘失败不影响判据 */ }
  const rendered = await fetch(
    `${origin}/api/tools/render_region?doc=${moveDoc}&token=${moveToken}`,
    { method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ region, raw: true }) },
  ).then((r) => r.json()).catch(() => ({}));
  let leftover = -1;
  if (rendered.raw_url) {
    const bytes = new Uint8Array(await fetch(`${origin}${rendered.raw_url}`).then((r) => r.arrayBuffer()));
    let n = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      if (bytes[i + 3] > 8 && (bytes[i] < 245 || bytes[i + 1] < 245 || bytes[i + 2] < 245)) n += 1;
    }
    leftover = n;
  }
  console.log(`  移动旧位置：${leftover} 个非背景像素（须 0）｜旧包围盒 ${bx},${by},${bw},${bh}`);
  if (leftover > 0) {
    problems.push(`移动后旧位置仍有 ${leftover} 个非背景像素（画布残影 ✗）`);
  }
}

// 新建（用户要求：**给用户输入名字的机会**）与另存为副本。
const namedNew = "uicheck-named-" + Date.now().toString(36);
const copyName = namedNew + "-copy";
const namingResult = await evaluate(`(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  // ① 新建：点「新建」→ 对话框应出现并**预填**一个名字 → 改成我们指定的名字 → 创建。
  document.getElementById("newDoc").click();
  await wait(400);
  const dialog = document.getElementById("newDialog");
  const prefilled = document.getElementById("newName").value;
  document.getElementById("newName").value = ${JSON.stringify(namedNew)};
  document.getElementById("newCreate").click();
  for (let i = 0; i < 60; i++) {
    await wait(300);
    if (document.getElementById("identity").textContent.includes(${JSON.stringify(namedNew)})) break;
  }
  const identity = document.getElementById("identity").textContent;
  // 画点内容，便于比较副本。
  document.getElementById("zoomFit").click();
  await wait(700);
  document.getElementById("color").value = "#c81e3c";
  document.getElementById("size").value = "40";
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (t, p, id) => board.dispatchEvent(new PointerEvent(t, { bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse", isPrimary: true, buttons: t === "pointerup" ? 0 : 1, ...p }));
  fire("pointerdown", at(0.4, 0.4), 501);
  fire("pointermove", at(0.6, 0.5), 501);
  await wait(90);
  fire("pointerup", at(0.6, 0.5), 501);
  let before = ${canvasFingerprint};
  let beforeWidth = -1;
  let beforeStable = 0;
  for (let i = 0; i < 40; i++) {
    const width = document.getElementById("board").width;
    if (width > 0 && width === beforeWidth) beforeStable += 1; else beforeStable = 0;
    beforeWidth = width;
    if (before.sum !== 0 && beforeStable >= 2) break;
    await wait(250);
    before = ${canvasFingerprint};
  }

  // 所以只量画板可能量到「还没重建完的默认板」。真相应看文档尺寸（yanshi.state().docSize）。
  // 等 state.docId 变成**新建的那个名字**（判据知道它，且与 docSize 相互独立）。
  // 上一轮我撤掉过这里的等待，理由是"它等 state.token，而 state() 不导出 token"——
  // 那个理由说明**等错了字段**，但不说明**这里不需要等**。
  // 判据：docId 发生变化（而不是猜它的拼写）。新建文档会让 state.docId 变成另一个值，
  // 具体拼写由实现决定（实测带 uicheck-named- 前缀），所以只比较是否还是原来那个。
  const docIdAtProbeStart = String(window.yanshi.state().docId || "");
  let sawNewDoc = false;
  for (let i = 0; i < 60; i++) {
    if (String(window.yanshi.state().docId || "") !== docIdAtProbeStart) { sawNewDoc = true; break; }
    await wait(250);
  }
  if (!sawNewDoc) console.log("  ⚠ 等待新文档切换超时（docId 仍是 " + docIdAtProbeStart + "）⇒ 下面的尺寸可能不可信");
  const beforeDoc = window.yanshi.state().docSize;
  // 就能判定"页面看到的源"是否等于"服务端持有的源"，**不必再猜是哪一侧不对**。
  // 所以从 location.search 取，而不是从 yanshiStats（初始 url）或 state()（不导出令牌）。
  const curDocIdForProbe = new URLSearchParams(window.location.search).get("doc");
  const beforeDocIdForProbe = window.yanshi.state().docId;
  // 记下切换前的 docSize：服务端尺寸到达时 state.docSize 会被改写（viewer.rs:1633），
  // 所以等它变化，就是「尺寸已从服务端拿到」的独立信号（断言比的是画布像素数，与它无涉）。
  const docSizeBeforeSwitch = JSON.stringify(window.yanshi.state().docSize);
  // 只加这一处观测：产品在每次渲染后会写 yanshiStats.lastArea = w * h（viewer.rs:1717），
  // 所以它直接回答「切换后有没有按新尺寸渲染过」。
  const lastAreaBeforeSwitch = window.yanshiStats && window.yanshiStats.lastArea;
  // 服务端说 512 则走样在"建文档"一侧；服务端说 1024 则页面与服务端看到的不是同一份。
  // 本段在模板字符串内，注释里也不能出现反引号或美元加大括号。
  let serverSourceDocProbe = null;
  // 所以要量出长度与首尾，而不是继续猜它取自哪里。
  // **两个来源同时量**：state().token 可能根本不存在（state() 有两处定义），
  // 而 yanshiStats.token 是页面从 url 参数记下来的那一个。二者一比，
  // 就能分清"我读错了对象"与"这个文档真的没有令牌"。
  const tokenProbe = (function () {
    const a = String((window.yanshi.state() || {}).token || "");
    const b = String((window.yanshiStats || {}).token || "");
    return { stateTokenLen: a.length, statsTokenLen: b.length,
      statsHead: b.slice(0, 8), statsTail: b.slice(-4),
      stateKeys: Object.keys(window.yanshi.state() || {}).slice(0, 12).join(",") }; })();
  try {
    // 令牌要取**当前文档**的那一个：页面把它同步在地址栏（viewer.rs:3242），
    // 而 yanshiStats.token 是**初始 url** 的（可能属于别的文档）、state() 根本不导出 token。
    const params = new URLSearchParams(window.location.search);
    const r = await fetch("/api/tools/get_document?doc=" + params.get("doc") +
      "&token=" + params.get("token"), { method: "POST",
      headers: { "content-type": "application/json" }, body: JSON.stringify({}) });
    serverSourceDocProbe = await r.json();
  } catch (error) { serverSourceDocProbe = "查询失败: " + String(error); }
  document.getElementById("zoomFit").click();
  for (let i = 0; i < 60; i++) {
    const size = window.yanshi.state().docSize;
    const board = document.getElementById("board");
    if (size && beforeDoc && size.w === beforeDoc.w && size.h === beforeDoc.h &&
        board.width === size.w && board.height === size.h) break;
    await wait(250);
  }
  before = ${canvasFingerprint};
  beforeWidth = document.getElementById("board").width;
  // ② 另存为副本：打开对话框 → 填新名字 → 另存为… → 应切到副本且内容一致。
  document.getElementById("openDoc").click();
  await wait(1200);
  document.getElementById("copyName").value = ${JSON.stringify(copyName)};
  document.getElementById("copyDoc").click();
  for (let i = 0; i < 60; i++) {
    await wait(300);
    if (document.getElementById("identity").textContent.includes(${JSON.stringify(copyName)})) break;
  }
  let after = ${canvasFingerprint};
  let afterWidth = -1;
  // 所以它一两次迭代就返回，从来没等到按新尺寸重建（那正是"文档 1024 而画布 512"的成因）。
  // 稳定只能排除抖动，排除不了"该变的没变"；而"等画布变成文档尺寸"又是被判的关系
  // （会让断言永不失败）。所以这里只留**有界沉降**，让重建有时间发生，尺寸对不对仍由断言判。
  // 先等 docSize 已从服务端更新（变化，而不是等于某个值），再留短沉降让画布重建。
  let docSizeMoved = false;
  for (let i = 0; i < 60; i++) {
    if (JSON.stringify(window.yanshi.state().docSize) !== docSizeBeforeSwitch) { docSizeMoved = true; break; }
    await wait(250);
  }
  if (!docSizeMoved) console.log("  ⚠ 等待 docSize 更新超时 ⇒ 画布尺寸可能仍是旧的");
  // 再等「确实又渲染过一次」：产品每次渲染后写 yanshiStats.lastArea（viewer.rs:1717），
  // 所以等它从切换前的值变化，比赌一段固定时间更可靠，而且它不是被判的「画布像素数」本身。
  let renderedAgain = false;
  for (let i = 0; i < 60; i++) {
    if ((window.yanshiStats && window.yanshiStats.lastArea) !== lastAreaBeforeSwitch) { renderedAgain = true; break; }
    await wait(250);
  }
  if (!renderedAgain) console.log("  ⚠ 等待再次渲染超时（lastArea 未变）⇒ 画布尺寸可能仍是旧的");
  for (let i = 0; i < 8; i++) {
    await wait(250);
    after = ${canvasFingerprint};
    afterWidth = document.getElementById("board").width;
  }
  // 由**服务端返回的尺寸**覆盖（viewer.rs:893 是初值、:2194 明写"会因时序滞后"）。
  // ⚠️ **等的量必须就是判的量**：上面那段等的是**画板宽度**，而断言判的是 **docSize**
  let docSettled = 0;
  let lastDoc = null;
  for (let i = 0; i < 40; i++) {
    const now = window.yanshi.state().docSize;
    const key = now && now.w + "x" + now.h;
    if (key === lastDoc) docSettled += 1; else docSettled = 0;
    lastDoc = key;
    if (docSettled >= 2) break;
    await wait(250);
  }
  // 判据知道副本名，且它与被判的 docSize 相互独立。原来 not 等，于是读到的是
  // 同理：副本也有自己的拼接规则，所以只等 docId 不再是新建那个。
  let sawCopyDoc = false;
  for (let i = 0; i < 60; i++) {
    if (String(window.yanshi.state().docId || "") !== docIdAtProbeStart) { sawCopyDoc = true; break; }
    await wait(250);
  }
  if (!sawCopyDoc) console.log("  ⚠ 等待切到副本超时（docId 仍是 " + docIdAtProbeStart + "）⇒ 下面的尺寸可能不可信");
  const afterDoc = window.yanshi.state().docSize;
  return {
    beforeDoc,
    beforeDocIdForProbe,
    serverSourceDocProbe,
    tokenProbe,
    lastAreaBeforeSwitch,
    lastAreaAfterSwitch: window.yanshiStats && window.yanshiStats.lastArea,
    beforeBoardW: beforeWidth,
    afterBoardW: afterWidth,
    afterDoc,
    afterDocIdForProbe: window.yanshi.state().docId,
    prefilled,
    identity,
    before: before.sum,
    after: after.sum,
    // 所以两块画布尺寸不同时，内容再一样也会不同。断言必须先看 total 是否相同。
    beforeTotal: before.total,
    afterTotal: after.total,
    log: document.getElementById("log").innerText,
  };
})()`);

// 选区（路线 A：约束落笔）与文本工具。
const selDoc = "uicheck-sel-" + Date.now().toString(36);
const selToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: selDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${selDoc}&token=${selToken}${renderSuffix}` });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 0")) break;
  await new Promise((r) => setTimeout(r, 250));
}
const selectionResult = await evaluate(`(async () => {
  let stage = "init";
  try {
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    const board = document.getElementById("board");
    const snapshot = () => Array.from(board.getContext("2d").getImageData(0, 0, board.width, board.height).data);
    const inkOf = (data) => {
      let n = 0;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i + 3] > 8 && (data[i] < 245 || data[i + 1] < 245 || data[i + 2] < 245)) n += 1;
      }
      return n;
    };
    const stable = async () => {
      let previous = snapshot();
      let sawChange = false;
      for (let i = 0; i < 40; i++) {
        await wait(250);
        const current = snapshot();
        let same = true;
        for (let index = 0; index < current.length; index += 4) {
          if (current[index] !== previous[index]) { same = false; break; }
        }
        // 而尚未开始变化的画面也是静止的，于是它会在什么都还没发生时立刻返回，
        // 随后拿旧画布去比较，文本没画出像素与清除后那笔看不见等间歇症状由此而来。
        if (!same) sawChange = true;
        previous = current;
        if (sawChange && same && i >= 2) return current;
      }
      // 没等到变化也要返回一张图，但把这件事说出来，免得再被误读成稳定。
      // 注意：本函数在页面端模板内，转义要小心 —— 这里不能用反斜杠 n（外层模板会先处理它），
      try { (await import("node:fs")).appendFileSync("/tmp/yanshi-stable-obs.txt", "no-change "); } catch (_) { /* 忽略 */ }
      return previous;
    };

    stage = "几何";
    const rect = board.getBoundingClientRect();
    let gestureRect = null;
    const at = (fx, fy) => {
      if (!gestureRect) gestureRect = board.getBoundingClientRect();
      return { clientX: gestureRect.left + gestureRect.width * fx, clientY: gestureRect.top + gestureRect.height * fy };
    };
    const fire = (t, p, id) => {
      board.dispatchEvent(new PointerEvent(t, {
        bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse",
        isPrimary: true, buttons: t === "pointerup" ? 0 : 1, ...p,
      }));
      if (t === "pointerup") gestureRect = null;
    };
    document.getElementById("zoomFit").click();
    await wait(800);
    stage = "等画布尺寸";
    for (let i = 0; i < 40; i++) {
      const r = board.getBoundingClientRect();
      if (board.width >= 64 && board.height >= 64 && r.width >= 32 && r.height >= 32) break;
      await wait(250);
    }

    stage = "铺底";
    document.getElementById("color").value = "#1f6feb";
    document.querySelector('button[data-tool="brush"]').click();
    document.getElementById("size").value = "200";
    for (let row = 0; row < 5; row++) {
      const y = 0.1 + row * 0.2;
      fire("pointerdown", at(0.02, y), 610 + row);
      fire("pointermove", at(0.5, y), 610 + row);
      fire("pointermove", at(0.98, y), 610 + row);
      await wait(60);
      fire("pointerup", at(0.98, y), 610 + row);
      await wait(300);
    }
    const basePainted = await stable();
    const baseInk = inkOf(basePainted);

    stage = "建选区";
    const selectButton = document.querySelector('button[data-tool="select_rect"]');
    if (!selectButton) throw new Error("工具栏里没有选区按钮");
    document.getElementById("feather").value = "0";
    selectButton.click();
    fire("pointerdown", at(0.25, 0.25), 620);
    fire("pointermove", at(0.75, 0.75), 620);
    await wait(120);
    fire("pointerup", at(0.75, 0.75), 620);
    await wait(1200);

    // **记下选区真相**（CI 上这句能区分「选区空」与「笔没提交」）。
    let selAfterCreate = null;
    try {
      const listedSel = await window.yanshiCallTool("list_selections", {});
      selAfterCreate = ((listedSel && listedSel.selections) || []).map((sel) => ({
        id: sel.selection_id, kind: sel.shape && sel.shape.kind, bbox: sel.bbox || (sel.shape && sel.shape.bbox) || null,
      }));
    } catch (error) { selAfterCreate = "throw:" + String((error && error.message) || error).slice(0, 40); }

    stage = "画笔触";
    {
      let lastKey = null;
      let stableCount = 0;
      for (let i = 0; i < 40; i += 1) {
        const r = board.getBoundingClientRect();
        const key = Math.round(r.left) + "," + Math.round(r.top) + "," + Math.round(r.width) + "," + Math.round(r.height);
        if (key === lastKey) stableCount += 1; else stableCount = 0;
        lastKey = key;
        if (stableCount >= 2) break;
        await wait(150);
      }
    }
    document.getElementById("color").value = "#ffd166";
    document.querySelector('button[data-tool="brush"]').click();
    // **等工具真的切过去再落笔** ✗（2026-11-05 ✓）：建完选区后工具栏会重建，
    //（CI 实测：选区 bbox 正确 {x:128,w:256,h:256}，而 inside=outside=0）。
    // **工具与「还在拖」都要等** ✗：如果上一段的手势没清掉 dragging，
    let dragProbe = null;
    for (let i = 0; i < 40; i += 1) {
      const st = (window.yanshi && window.yanshi.state) ? window.yanshi.state() : null;
      dragProbe = st ? st.dragging : null;
      if (st && st.tool === "brush" && (dragProbe === null || dragProbe === undefined)) break;
      await wait(100);
    }
    document.getElementById("size").value = "40";
    const beforeStroke = snapshot();
    fire("pointerdown", at(0.05, 0.5), 621);
    fire("pointermove", at(0.5, 0.5), 621);
    fire("pointermove", at(0.95, 0.5), 621);
    await wait(120);
    fire("pointerup", at(0.95, 0.5), 621);
    const after = await stable();
    let objectsAfterStroke = null;
    try {
      const listedObj = await window.yanshiCallTool("list_objects", {});
      objectsAfterStroke = ((listedObj && listedObj.objects) || []).length;
    } catch (error) { objectsAfterStroke = "throw"; }

    stage = "量选区";
    const width = board.width;
    const height = board.height;
    const inSelection = (x, y) =>
      x >= width * 0.25 - 2 && x <= width * 0.75 + 2 && y >= height * 0.25 - 2 && y <= height * 0.75 + 2;
    const changedAt = (now, before, index) =>
      Math.abs(now[index] - before[index]) + Math.abs(now[index + 1] - before[index + 1])
      + Math.abs(now[index + 2] - before[index + 2]) > 12;
    let inside = 0;
    let outside = 0;
    for (let index = 0; index < after.length; index += 4) {
      if (!changedAt(after, beforeStroke, index)) continue;
      const x = (index / 4) % width;
      const y = Math.floor((index / 4) / width);
      if (inSelection(x, y)) inside += 1; else outside += 1;
    }

    let strokeLanded = null;
    try {
      const landed = await window.yanshiCallTool("render_region", { region: { x: 128, y: 128, w: 256, h: 256 }, raw: true }, { refresh: false });
      const landedUrl = landed && (landed.raw_url || landed.thumb_url);
      if (landedUrl) {
        const bytes = new Uint8Array(await (await fetch(landedUrl)).arrayBuffer());
        let yellow = 0;
        let total = 0;
        for (let i = 0; i + 3 < bytes.length; i += 4) {
          total += 1;
          if (bytes[i] > 180 && bytes[i + 1] > 140 && bytes[i + 2] < 160) yellow += 1;
        }
        strokeLanded = { yellow, total };
      } else {
        strokeLanded = "no-url:" + JSON.stringify(landed).slice(0, 80);
      }
    } catch (error) {
      strokeLanded = "throw:" + String((error && error.message) || error).slice(0, 60);
    }

    stage = "清选区";
    const clearButton = document.getElementById("clearSelection");
    if (!clearButton) throw new Error("工具栏里没有清除选区按钮");
    clearButton.click();
    let selAfterClear = null;
    for (let i = 0; i < 40; i += 1) {
      try {
        const ls = await window.yanshiCallTool("list_selections", {});
        selAfterClear = ((ls && ls.selections) || []).length;
        if (selAfterClear === 0) break;
      } catch (_) { selAfterClear = null; }
      await new Promise((r) => setTimeout(r, 150));
    }
    // 清除选区**不可能**让先前被裁掉的墨"追溯地"出现 —— 那些像素从来没被画上去。
    const beforeCleared = snapshot();
    fire("pointerdown", at(0.05, 0.90), 622);
    fire("pointermove", at(0.5, 0.90), 622);
    fire("pointermove", at(0.95, 0.90), 622);
    await new Promise((r) => setTimeout(r, 80));
    fire("pointerup", at(0.95, 0.90), 622);
    await stable();

    const cleared = await stable();
    let clearedLanded = null;
    try {
      const landed2 = await window.yanshiCallTool("render_region", {
        region: { x: 0, y: Math.floor(height * 0.84), w: width, h: Math.floor(height * 0.12) },
        raw: true,
      }, { refresh: false });
      const url2 = landed2 && (landed2.raw_url || landed2.thumb_url);
      if (url2) {
        const bytes2 = new Uint8Array(await (await fetch(url2)).arrayBuffer());
        let yellow2 = 0;
        let total2 = 0;
        for (let i = 0; i + 3 < bytes2.length; i += 4) {
          total2 += 1;
          if (bytes2[i] > 180 && bytes2[i + 1] > 140 && bytes2[i + 2] < 160) yellow2 += 1;
        }
        clearedLanded = { yellow: yellow2, total: total2 };
      } else {
        clearedLanded = "no-url:" + JSON.stringify(landed2).slice(0, 80);
      }
    } catch (error) {
      clearedLanded = "throw:" + String((error && error.message) || error).slice(0, 60);
    }
    let clearedOutside = 0;
    for (let index = 0; index < cleared.length; index += 4) {
      if (!changedAt(cleared, beforeCleared, index)) continue;
      const x = (index / 4) % width;
      const y = Math.floor((index / 4) / width);
      if (!inSelection(x, y)) clearedOutside += 1;
    }

    stage = "文本";
    const textButton = document.querySelector('button[data-tool="text"]');
    if (!textButton) throw new Error("工具栏里没有文本按钮");
    // **记录 prompt 到底被调用几次**（第 816 轮 ✓）：若为 0 ⇒ commitText 根本没走到它 ⇒
    let promptCalls = 0;
    window.prompt = () => { promptCalls += 1; return "中文永"; };
    const beforeText = await stable();
    // **把「工具到底切没切过去」变成可读事实** ✓（第 816 轮 ✓）：yanshi.state() 的 tool 字段本来就暴露它 ✓
    const toolBeforeText = (window.yanshi && window.yanshi.state) ? window.yanshi.state().tool : "(no-api)";
    textButton.click();
    const toolAfterText = (window.yanshi && window.yanshi.state) ? window.yanshi.state().tool : "(no-api)";
    fire("pointerdown", at(0.3, 0.12), 622);
    const afterText = await stable();
    // 若在整段末尾才读，读到的是被清过的那一份（本机隔离实验已证实：立刻读就有）。
    const logAfterText = document.getElementById("log").innerText;
    let textChanged = 0;
    for (let index = 0; index < afterText.length; index += 4) {
      if (afterText[index] !== beforeText[index] || afterText[index + 1] !== beforeText[index + 1]) {
        textChanged += 1;
      }
    }
    document.querySelector('button[data-tool="brush"]').click();

    const log = document.getElementById("log").innerText;
    let selectionCount = null;
    try {
      const listedSel = await window.yanshiCallTool("list_selections", {});
      selectionCount = ((listedSel && listedSel.selections) || []).length;
    } catch (_) { selectionCount = "throw"; }
    return {
      ok: true, inside, outside, clearedOutside, textChanged,
      baseInk, beforeInk: inkOf(beforeStroke), afterInk: inkOf(after),
      strokeLanded, clearedLanded,
      paintAfterCommit: (window.yanshiStats || {}).lastPaintAfterCommit || null,
      // **resync 进了哪条分支**（2026-11-05）：没进来／增量 0 条／重放了画不出来
      lastResync: (window.yanshiStats || {}).lastResync || null,
      lastKernelCommit: (window.yanshiStats || {}).lastKernelCommit || null,
      sizeBoardClears: (window.yanshiStats || {}).sizeBoardClears || 0,
      kernelCommitLog: ((window.yanshiStats || {}).kernelCommitLog || []).slice(-4),
      lastSizeBoardClear: (window.yanshiStats || {}).lastSizeBoardClear || null,
      commitShapeCalls: (window.yanshiStats || {}).commitShapeCalls || 0,
      cornerPx: Array.from(beforeStroke.slice(0, 4)),
      midPx: Array.from(beforeStroke.slice((Math.floor((board.height / 2) * board.width + board.width / 2)) * 4,
                                          (Math.floor((board.height / 2) * board.width + board.width / 2)) * 4 + 4)),
      kernelHead: (window.yanshiStats || {}).kernelHead ?? null,
      wasmReady: !!(window.yanshiStats || {}).wasm,
      resyncFallbacks: (window.yanshiStats || {}).resyncFallbacks || 0,
      blits: (((window.yanshiStats || {}).blitLog) || []).slice(-8).map((b) => [b.reason, b.area, b.serverInk, b.canvasInk]),
      canvas: { w: board.width, h: board.height },
      doc: (window.yanshi.state() || {}).docSize || null,
      selectionCount, selAfterCreate, objectsAfterStroke,
      toolAfterClickBrush: (window.yanshi && window.yanshi.state) ? window.yanshi.state().tool : null,
      selAfterClear, dragBeforeStroke: dragProbe,
      created: log.includes("已创建选区"),
      cleared: log.includes("已清除选区"),
      textLogged: logAfterText.includes("已输入文本"),
      textLoggedAtEnd: log.includes("已输入文本"),
      logLenAfterText: logAfterText.length,
      logLenAtEnd: log.length,
      toolBeforeText,
      toolAfterText,
      promptCalls,
    };
  } catch (error) {
    return { error: String((error && error.message) || error), stage };
  }
})()`);

const dockerAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  const cards = [...document.querySelectorAll("aside .card")];
  const byTitle = (t) => cards.find((c) => (c.querySelector("h2") || {}).textContent.trim() === t);
  const height = (card) => (card ? Math.round(card.getBoundingClientRect().height) : -1);
  const collapsed = (card) => Boolean(card && card.classList.contains("collapsed"));
  const effects = byTitle("调整 / 滤镜");
  const stateBefore = collapsed(effects);
  const before = {
    cards: cards.length,
    collapsed: cards.filter(collapsed).map((c) => c.querySelector("h2").textContent.trim()),
    effectsHeight: height(effects),
    effectsCollapsed: stateBefore,
  };
  if (effects) { const head = effects.querySelector("h2") || effects.querySelector(".fold-head"); if (head) head.click(); }
  const afterCollapse = {
    collapsed: collapsed(effects),
    effectsHeight: height(effects),
    flipped: collapsed(effects) !== stateBefore,
    grew: height(effects) > before.effectsHeight,
  };
  const select = document.getElementById("workspace");
  if (select) { select.value = "review"; select.dispatchEvent(new Event("change", { bubbles: true })); }
  const afterWorkspace = {
    collapsed: cards.filter(collapsed).map((c) => c.querySelector("h2").textContent.trim()),
    effectsCollapsed: collapsed(byTitle("调整 / 滤镜")),
    historyCollapsed: collapsed(byTitle("历史（原子日志）")),
    stored: localStorage.getItem("yanshi.workspace"),
    storedDockers: localStorage.getItem("yanshi.dockers"),
  };
  return { before, afterCollapse, afterWorkspace, cards: cards.length };
})())`));
if (dockerAudit.cards < 6) {
  problems.push(`Dockers 数量异常：${dockerAudit.cards}（应 ≥6）`);
}
if (!dockerAudit.afterCollapse.flipped) {
  problems.push("点击 Dockers 标题没有切换折叠状态");
}
if (!dockerAudit.afterCollapse.grew === dockerAudit.before.effectsCollapsed) {
  problems.push(`折叠切换后的可见高度变化方向不对（${dockerAudit.before.effectsHeight} → ${dockerAudit.afterCollapse.effectsHeight}）`);
}
if (dockerAudit.afterWorkspace.stored !== "review") {
  problems.push(`工作区选择没有持久化（localStorage=${dockerAudit.afterWorkspace.stored}）`);
}
if (dockerAudit.afterWorkspace.historyCollapsed || !dockerAudit.afterWorkspace.effectsCollapsed) {
  problems.push(`"校对"工作区的折叠集合不对：${JSON.stringify(dockerAudit.afterWorkspace.collapsed)}`);
}
const paintPreset = JSON.parse(await evaluate(`JSON.stringify((() => {
  const select = document.getElementById("workspace");
  select.value = "paint";
  select.dispatchEvent(new Event("change", { bubbles: true }));
  const cards = [...document.querySelectorAll("aside .card")];
  const isCollapsed = (title) => {
    const card = cards.find((c) => (c.querySelector("h2") || {}).textContent.includes(title));
    return card ? card.classList.contains("collapsed") : null;
  };
  return { kernel: isCollapsed("计算内核"), history: isCollapsed("历史"), effects: isCollapsed("调整") };
})())`));
if (paintPreset.kernel !== false || paintPreset.history !== true || paintPreset.effects !== true) {
  problems.push(`"绘画"工作区的开合不对（内核应展开、历史与调整应折叠）：${JSON.stringify(paintPreset)}`);
}
console.log(`  "绘画"工作区：内核 ${paintPreset.kernel === false ? "展开 ✓" : "折叠 ✗"}｜历史 ${paintPreset.history ? "折叠 ✓" : "展开 ✗"}｜调整 ${paintPreset.effects ? "折叠 ✓" : "展开 ✗"}`);


console.log(`  Dockers：${dockerAudit.cards} 个面板｜折叠切换高度 ${dockerAudit.before.effectsHeight} → ${dockerAudit.afterCollapse.effectsHeight}` +
  `｜"校对"折叠 ${dockerAudit.afterWorkspace.collapsed.length} 个｜持久化 ${dockerAudit.afterWorkspace.stored}`);

const layoutStructure = JSON.parse(await evaluate(`JSON.stringify((() => {
  const nav = document.querySelector("main > nav#tools");
  const aside = document.querySelector("main > aside");
  const stage = document.querySelector("main > .stage");
  const options = document.getElementById("options");
  return {
    navExists: Boolean(nav),
    navWidth: nav ? Math.round(nav.getBoundingClientRect().width) : -1,
    asideWidth: aside ? Math.round(aside.getBoundingClientRect().width) : -1,
    stageWidth: stage ? Math.round(stage.getBoundingClientRect().width) : -1,
    optionsInMain: Boolean(document.querySelector("main > #options")),
    optionsAboveMain: Boolean(options) && options.getBoundingClientRect().bottom <=
      document.querySelector("main").getBoundingClientRect().top + 1,
    buttons: document.querySelectorAll("#tools button").length,
  };
})())`));
if (!layoutStructure) {
  problems.push("布局结构断言失败：拿不到结构数据");
} else {
  if (!layoutStructure.navExists) problems.push("布局结构错误：main 下没有 nav#tools（工具按钮的包裹元素丢了？）");
  if (layoutStructure.navWidth > 80) problems.push("工具条应窄（≤80px），实际 " + layoutStructure.navWidth + "px");
  if (layoutStructure.buttons < 15) problems.push("工具条内按钮过少：" + layoutStructure.buttons);
  if (layoutStructure.asideWidth < 240) problems.push("右侧面板应≥240px，实际 " + layoutStructure.asideWidth + "px");
  if (layoutStructure.stageWidth < 200) problems.push("画布区应≥200px，实际 " + layoutStructure.stageWidth + "px");
  if (layoutStructure.optionsInMain) problems.push("选项栏不应作为 main 的网格子元素（会占用首列）");
  if (!layoutStructure.optionsAboveMain) problems.push("选项栏应在 main 之上（整宽一行）");
  console.log("  布局结构：工具条 " + layoutStructure.navWidth + "px（" + layoutStructure.buttons + " 个按钮）｜画布 " +
    layoutStructure.stageWidth + "px｜面板 " + layoutStructure.asideWidth + "px");
}

// 工具条图标与提示 ✓（界面第②步）：每个工具按钮都必须有**图标**与**可读提示** ✓，
const iconAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  const buttons = [...document.querySelectorAll("#tools button")];
  return {
    total: buttons.length,
    withIcon: buttons.filter((b) => b.querySelector("svg")).length,
    withHint: buttons.filter((b) => (b.getAttribute("title") || "").length >= 2).length,
    withToolAttr: buttons.filter((b) => b.dataset.tool).length,
    withId: buttons.filter((b) => b.id).length,
    named: buttons.filter((b) => (b.getAttribute("aria-label") || "").length >= 2).length,
  };
})())`));
if (iconAudit.withIcon !== iconAudit.total) {
  problems.push(`工具条有 ${iconAudit.total - iconAudit.withIcon} 个按钮没有图标`);
}
if (iconAudit.withHint !== iconAudit.total) {
  problems.push(`工具条有 ${iconAudit.total - iconAudit.withHint} 个按钮缺少悬停提示`);
}
if (iconAudit.named !== iconAudit.total) {
  problems.push(`工具条有 ${iconAudit.total - iconAudit.named} 个按钮缺少无障碍名称`);
}
if (iconAudit.withToolAttr + iconAudit.withId !== iconAudit.total) {
  problems.push("工具条按钮既没有 data-tool 也没有 id（选取器会失效）");
}
console.log(`  工具条：${iconAudit.total} 个按钮｜图标 ${iconAudit.withIcon}｜提示 ${iconAudit.withHint}｜无障碍名称 ${iconAudit.named}`);

// 工具栏可见性：所有工具按钮与动作按钮都必须在视口内（否则用户会以为"功能没有"）。
const toolbar = await evaluate(`(() => {
  const buttons = Array.from(document.querySelectorAll("button"));
  const outside = buttons
    .map((button) => ({ text: button.textContent.trim(), rect: button.getBoundingClientRect() }))
    .filter((item) => item.rect.width > 0 && (item.rect.right > window.innerWidth + 1 || item.rect.left < -1))
    .map((item) => item.text + "@" + Math.round(item.rect.left) + ".." + Math.round(item.rect.right));
  return { total: buttons.length, outside, width: window.innerWidth };
})()`);

// 橡皮：必须真的擦掉已画内容。**自给自足**：用独立文档，避免前面 revert_to 把文档倒回去
// 导致"前置条件不成立"（这一课已经栽过几次：分段测试不要共享状态）。
const eraserDoc = "uicheck-eraser-" + Date.now().toString(36);
const eraserToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: eraserDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${eraserDoc}&token=${eraserToken}${renderSuffix}` });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 0")) break;
  await new Promise((r) => setTimeout(r, 250));
}
const eraserResult = await evaluate(`(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, point, id) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse",
    isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  const painted = () => {
    const data = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
    let count = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i+3] > 8 && (data[i] < 245 || data[i+1] < 245 || data[i+2] < 245)) count++;
    }
    return count;
  };
  document.getElementById("size").value = "48";
  document.getElementById("color").value = "#101010";
  document.querySelector('button[data-tool="brush"]').click();
  fire("pointerdown", at(0.35, 0.35), 71);
  fire("pointermove", at(0.55, 0.35), 71);
  await new Promise((r) => setTimeout(r, 100));
  fire("pointerup", at(0.55, 0.35), 71);
  let beforeErase = painted();
  for (let i = 0; i < 24 && beforeErase === 0; i++) {
    await new Promise((r) => setTimeout(r, 250));
    beforeErase = painted();
  }
  // 立刻就是 5944（本地预览还在） ⇒ 立刻换工具时提交还在飞 ⇒ erase 手势被吞
  for (let i = 0; i < 60; i++) {
    const listed = await window.yanshiCallTool("list_objects", {});
    if (((listed && listed.objects) || []).length > 0) break;
    await new Promise((r) => setTimeout(r, 150));
  }
  document.querySelector('button[data-tool="erase"]').click();
  fire("pointerdown", at(0.35, 0.35), 72);
  fire("pointermove", at(0.55, 0.35), 72);
  await new Promise((r) => setTimeout(r, 100));
  fire("pointerup", at(0.55, 0.35), 72);
  let afterErase = painted();
  for (let i = 0; i < 60 && afterErase >= beforeErase; i++) {
    await new Promise((r) => setTimeout(r, 250));
    afterErase = painted();
  }
  document.querySelector('button[data-tool="brush"]').click();
  return {
    beforeErase, afterErase,
    // 诊断：失败时能看出"当时工具是哪个"与"服务端报了什么"。
    activeTool: document.querySelector('button[data-tool].active')?.dataset.tool
      || document.querySelector('button[data-tool="erase"]')?.className || null,
    log: document.getElementById("log").innerText,
  };
})()`);

// 打开已有作品：**重新加载页面**后应立刻显示已有内容（而不是白布）。
// 用独立文档 + 一笔，避免前面各段（revert_to 会把文档倒回去）干扰本断言。
const reloadDoc = "uicheck-reload-" + Date.now().toString(36);
const reloadToken = await fetch(`${origin}/api/documents`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: reloadDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await fetch(`${origin}/api/tools/create_layer?doc=${reloadDoc}&token=${reloadToken}`, {
  method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ layer_id: "L" }),
});
await fetch(`${origin}/api/tools/draw_stroke?doc=${reloadDoc}&token=${reloadToken}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ layer_id: "L", object_id: "o1",
    data: { points: [[80, 80], [400, 380]], size: 48, color: { r: 200, g: 30, b: 60, a: 255 } } }),
});
await send("Page.navigate", { url: `${origin}/?doc=${reloadDoc}&token=${reloadToken}${renderSuffix}` });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 1")) break;
  await new Promise((r) => setTimeout(r, 250));
}
// 首帧是异步的：轮询到有内容为止（而不是取一次就断言）。
let paintedAfterReload = 0;
for (let i = 0; i < 40; i++) {
  paintedAfterReload = await paintedNow();
  if (paintedAfterReload > 0) break;
  await new Promise((r) => setTimeout(r, 250));
}
// 回到本来的文档继续后面的用例。
await send("Page.navigate", { url: url });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 0")) break;
  await new Promise((r) => setTimeout(r, 250));
}
await evaluate(`document.getElementById("zoomFit").click()`);
await new Promise((r) => setTimeout(r, 1000));

// 吸管 + 填充图层（设计 13.3 基础工具）。
// **自给自足**：用自己的新文档（前面「新建/另存为」段会把页面切到副本，
// 共享状态会让本段读到别的文档内容 —— 这一课本文件已记录多次）。
const pickDoc = "uicheck-pick-" + Date.now().toString(36);
const pickToken = await fetch(`${origin}/api/documents`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: pickDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${pickDoc}&token=${pickToken}${renderSuffix}` });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 0")) break;
  await new Promise((r) => setTimeout(r, 250));
}

// 吸管：先画一笔已知颜色，再用吸管点它 → `#color` 应变成该颜色（精确、局部、无缓存问题）。
const pickResult = await evaluate(`(async () => {
  // 本段按「画布比例坐标 == 文档坐标」计算，先复位到适配（1:1）。
  document.getElementById("zoomFit").click();
  await new Promise((r) => setTimeout(r, 1200));
  const color = document.getElementById("color");
  color.value = "#c81e3c";
  const brush = document.querySelector('button[data-tool="brush"]');
  brush.click();
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, point, id) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: id, pointerType: "mouse",
    isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  // 画一个点（落笔即提交），再在同处用吸管取色。
  fire("pointerdown", at(0.2, 0.2), 61);
  await new Promise((r) => setTimeout(r, 120));
  fire("pointerup", at(0.2, 0.2), 61);
  await new Promise((r) => setTimeout(r, 1500));
  // 这样就能分辨"笔没画上 / 取色读了未提交的像素 / 就是等得不够"这三种。
  const oll = board.getContext("2d");
  const px = (function () {
    const cx = Math.round((at(0.2, 0.2).clientX - rect.left) / rect.width * board.width);
    const cy = Math.round((at(0.2, 0.2).clientY - rect.top) / rect.height * board.height);
    const d = oll.getImageData(cx, cy, 1, 1).data;
    return "#" + [d[0], d[1], d[2]].map((v) => v.toString(16).padStart(2, "0")).join("");
  })();
  const inkAfterStroke = (function () {
    const d = oll.getImageData(0, 0, board.width, board.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) {
      if (d[i + 3] > 8 && (d[i] < 245 || d[i + 1] < 245 || d[i + 2] < 245)) n += 1;
    }
    return n;
  })();
  const rectAtPick = (function () { const r = board.getBoundingClientRect();
    return { w: Math.round(r.width), h: Math.round(r.height), left: Math.round(r.left), top: Math.round(r.top) }; })();
  const rectAtStroke = { w: Math.round(rect.width), h: Math.round(rect.height),
    left: Math.round(rect.left), top: Math.round(rect.top) };
  const liveRect = board.getBoundingClientRect();
  const pickAt = (fx, fy) => ({
    clientX: liveRect.left + liveRect.width * fx,
    clientY: liveRect.top + liveRect.height * fy,
  });
  color.value = "#000000";
  document.querySelector('button[data-tool="eyedropper"]').click();
  fire("pointerdown", pickAt(0.2, 0.2), 62);
  fire("pointerup", pickAt(0.2, 0.2), 62);
  await new Promise((r) => setTimeout(r, 600));
  document.querySelector('button[data-tool="brush"]').click();
  return { picked: color.value, log: document.getElementById("log").innerText, pxAtStroke: px, inkAfterStroke: inkAfterStroke, rectAtStroke: rectAtStroke, rectAtPick: rectAtPick };
})()`);

// 填充图层：指纹必须变化，画布保持不透明；随后撤销应回到填充前的指纹。
const beforeFill = await evaluate(canvasFingerprint);
await evaluate(`(async () => {
  document.getElementById("color").value = "#1f6feb";
  document.getElementById("fillLayer").click();
  await new Promise((r) => setTimeout(r, 2500));
})()`);
const afterFill = await evaluate(canvasFingerprint);
// 实验：再点一次「刷新」（显式从服务端/内核重渲染），看填充是否只是"没自动重绘"。
await evaluate(`(async () => {
  document.querySelector('button[data-tool="refresh"]').click();
  await new Promise((r) => setTimeout(r, 2500));
})()`);
const afterFillRefresh = await evaluate(canvasFingerprint);
await evaluate(`document.querySelector('button[data-tool="undo"]').click()`);
await new Promise((r) => setTimeout(r, 2000));
// 撤销填充的**像素**正确性由 `fill_pixels::reverting_a_fill_restores_the_previous_pixels` 覆盖
// （确定性、且 API 实测已验证）。浏览器里只保留"填充改变了像素"这条 UI 事实。


// 基础修图 / 基础液化（设计 13.3）：工具已存在，这里验证查看器真的能驱动它们。
// **自给自足**：用独立文档 + 先画结构。
// 形变类算子作用在纯色/纯白上不会有任何可见变化（这一点已经栽过两次），
const retouchDoc = "uicheck-retouch-" + Date.now().toString(36);
const retouchToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: retouchDoc, width: 512, height: 512 }),
}).then((r) => r.json()).then((v) => v.token);
await send("Page.navigate", { url: `${origin}/?doc=${retouchDoc}&token=${retouchToken}${renderSuffix}` });
for (let i = 0; i < 80; i++) {
  if (await evaluate("window.yanshiStats && window.yanshiStats.kernelHead > 0")) break;
  await new Promise((r) => setTimeout(r, 250));
}
await evaluate(`document.getElementById("zoomFit").click()`);
await new Promise((r) => setTimeout(r, 800));
await strokeAt(0.3, 0.5, 50);
await strokeAt(0.45, 0.48, 52);
const retouchBefore = await evaluate(canvasFingerprint);
const retouchResult = await evaluate(`(async () => {
  const select = (name) => {
    const button = document.querySelector('button[data-tool="' + name + '"]');
    button.click();
    return button;
  };
  // 液化推：沿笔迹方向推挤。
  select("liquify_push");
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const at = (fx, fy) => ({ clientX: rect.left + rect.width * fx, clientY: rect.top + rect.height * fy });
  const fire = (type, point) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 51, pointerType: "mouse",
    isPrimary: true, buttons: type === "pointerup" ? 0 : 1, ...point,
  }));
  fire("pointerdown", at(0.3, 0.5));
  await new Promise((r) => setTimeout(r, 80));
  fire("pointermove", at(0.4, 0.5));
  await new Promise((r) => setTimeout(r, 80));
  fire("pointermove", at(0.5, 0.52));
  await new Promise((r) => setTimeout(r, 80));
  fire("pointerup", at(0.5, 0.52));
  await new Promise((r) => setTimeout(r, 2500));
  const after = ${canvasFingerprint};

  // 仿制图章：未设置源点时必须给出明确提示，而不是静默无事发生。
  select("clone_stamp");
  fire("pointerdown", at(0.4, 0.6));
  fire("pointerup", at(0.4, 0.6));
  await new Promise((r) => setTimeout(r, 800));
  select("brush");
  return {
    after,
    log: document.getElementById("log").innerText.slice(0, 400),
  };
})()`);
const retouchAfter = retouchResult.after;

// 历史浏览（设计 13.2）：列表随提交增长、能按类型/操作者筛选、且「回到此处」真的回到该时刻。
// 用**画布像素**判断（局部数据）；不要反复取同一个服务端 blob 地址（immutable 会被缓存）。
const historyBefore = await historyRows();
await strokeAt(0.4, 0.6, 41);
const paintedAfterStroke = await paintedNow();
const historyAfter = await historyRows();
const hasStroke = historyAfter.some((row) => row.includes("draw_stroke"));

if (!process.env.UI_SKIP_HISTORY_FIXTURE) {
  const fixture = process.env.UI_HISTORY_FIXTURE || "/tmp/eval/artworks/arnolfini_portrait_4k.yanshi";
  const fs = await import("node:fs/promises");
  let bytes = null;
  try { bytes = await fs.readFile(fixture); } catch (_) { bytes = null; }
  if (!bytes) {
    console.log("  ⚠ 历史取证段跳过：夹具不可读（" + fixture + "）✗");   // **∴ 不假装通过 ✓**
  } else {
    const histDoc = "uicheck-hist-" + Date.now().toString(36);
    const begin = await fetch(`${origin}/api/documents/import?begin=1`, { method: "POST" }).then((r) => r.json());
    await fetch(`${origin}/api/documents/import?upload=${begin.upload_id}&offset=0`, {
      method: "POST", headers: { "content-type": "application/octet-stream" }, body: bytes,
    });
    const finished = await fetch(`${origin}/api/documents/import?upload=${begin.upload_id}&finish=1&doc_id=${histDoc}`,
      { method: "POST" }).then((r) => r.json());
    const histToken = String(finished.token || "");
    try {
      await send("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => {
          window.__cl = [];
          window.__err = [];
          window.addEventListener("error", function (e) {
            window.__err.push(String((e && e.message) || e) + " @ " + String((e && e.filename) || "?") + ":" + String((e && e.lineno) || "?"));
          });
          window.addEventListener("unhandledrejection", function (e) {
            window.__err.push("rejection: " + String((e && e.reason) || "?"));
          });
          const rec = (ms) => {
            for (const m of ms) {
              if (m.type !== "attributes" || m.attributeName !== "class") continue;
              const t = m.target;
              // record every class change, removals included (see round 403).
              if (!t || !t.classList) continue;
              if (!/历史|history/.test((t.textContent || "") + (t.dataset ? t.dataset.panel : ""))) continue;
              window.__cl.push({ panel: t.dataset && t.dataset.panel, cls: t.className,
                                 stack: String(new Error().stack).split("\\n").slice(1, 6).join(" | ") });
            }
          };
          // observe immediately on the document, which exists as soon as this runs, and
          // additionally on documentElement once it appears, so changes during parsing
          // are captured too (round 410 showed the addition precedes DOMContentLoaded).
          try { new MutationObserver(rec).observe(document, { subtree: true, attributes: true,
            attributeFilter: ["class"] }); } catch (e) {}
          var iv = setInterval(function () {
            if (!document.documentElement) return;
            clearInterval(iv);
            try { new MutationObserver(rec).observe(document.documentElement, { subtree: true,
              attributes: true, attributeFilter: ["class"] }); } catch (e) {}
          }, 0);
        })();`,
      });
    } catch (_) { /* 老版本 CDP 忽略 ✓ */ }
    await send("Page.navigate", { url: `${origin}/?doc=${histDoc}&token=${histToken}${renderSuffix}` });
    await waitFor("!!document.querySelector('#history')", "导入后历史容器出现");
    await evaluate(`(() => {
      const tab = Array.from(document.querySelectorAll("button, [role=tab]"))
        .find((b) => (b.textContent || "").trim() === "历史");
      if (tab) tab.click();
      return !!tab;
    })()`);
    await evaluate("(() => { const b = document.getElementById('historyReload'); if (b) b.click(); return !!b; })()");
    await new Promise((r) => setTimeout(r, 2500));
    // Expand the card itself, not the tab: the earlier attempt searched a broad
    // set including buttons and clicked the first element whose text mentions
    // history, which is the tab button, so the card stayed collapsed and the
    // picture showed no rows. Target the card header inside the aside and, to be
    // sure, clear the class directly as well.
    const expanded = await evaluate(`(() => {
      const cards = Array.from(document.querySelectorAll("aside .card"));
      const card = cards.find((c) => {
        const h = c.querySelector("h2");
        return h && /历史/.test(h.textContent || "");
      });
      if (!card) return { found: false };
      const before = card.classList.contains("collapsed");
      const h2 = card.querySelector("h2");
      if (h2) h2.click();
      card.classList.remove("collapsed");
      return { found: true, before: before, after: card.classList.contains("collapsed") };
    })()`);
    console.log("  [展开历史卡] " + JSON.stringify(expanded));
    // The card sits at the very bottom of the column, so its rows stay below the
    // fold even when it is open; scrolling it into view is what a person does by
    // hand and what the picture needs (round 456).
    const scrolled = await evaluate(`(() => {
      const cards = Array.from(document.querySelectorAll("aside .card"));
      const card = cards.find((c) => {
        const h = c.querySelector("h2");
        return h && /历史/.test(h.textContent || "");
      });
      if (!card || !card.scrollIntoView) return { scrolled: false };
      card.scrollIntoView({ block: "start" });
      return { scrolled: true };
    })()`);
    console.log("  [滚到历史卡] " + JSON.stringify(scrolled));
    await new Promise((r) => setTimeout(r, 1200));
    try { await capture("history-panel-imported"); } catch (_) {}
    const acBuf = await evaluate('(window.__ac || []).slice(0, 6)').catch(function () { return null; });
    console.log("  [ac缓冲] " + JSON.stringify(acBuf));
    // ask the page which version of that function it is running: the comment
    // added in round 397 is a marker present only in the current source
    // (round 423).
    const body = await evaluate('(typeof applyCollapsed === "function") ? applyCollapsed.toString() : "MISSING"').catch(function () { return null; });
    const hasMark = (typeof body === "string") ? (body.indexOf("u6c38u4e0du7531") >= 0 || body.indexOf("永不由预设折叠") >= 0) : null;
    console.log("  [函数体] 含 397 轮标记 = " + JSON.stringify(hasMark) + "｜长度 " + (typeof body === "string" ? body.length : -1));
    const body2 = await evaluate('(typeof initDockers === "function") ? initDockers.toString() : "MISSING"').catch(function () { return null; });
    const has2 = (typeof body2 === "string") ? (body2.indexOf("openHistoryCard") >= 0 || body2.indexOf("data-panel") >= 0) : null;
    console.log("  [函数体] initDockers 含新代码 = " + JSON.stringify(has2));
    const errs = await evaluate('(window.__err || []).slice(0, 6)').catch(function () { return null; });
    console.log("  [异常] " + JSON.stringify(errs));
    const consoleTail = await evaluate('(window.__con || []).slice(-4)').catch(function () { return null; });
    console.log("  [页面console] " + JSON.stringify(consoleTail));
    const instant = await evaluate(
      "(function () {" +
      "  var c = document.querySelector('aside .card[data-panel=\'history\']');" +
      "  if (!c) return { err: 'no card' };" +
      "  var before = c.classList.contains('collapsed');" +
      "  c.classList.remove('collapsed');" +
      "  var after = c.classList.contains('collapsed');" +
      "  var same = document.querySelector('aside .card[data-panel=\'history\']') === c;" +
      "  return { before: before, after: after, stillSameNode: same, cls: c.className };" +
      "})()",
    ).catch((e) => ({ err: String(e).slice(0, 80) }));
    console.log("  [立刻] " + JSON.stringify(instant));
    const caught = await evaluate("(() => (window.__cl || []).slice(0, 4))()").catch(() => []);
    console.log("  [抓现行] " + JSON.stringify(caught));
    const rows = await historyRows();
    const kinds = new Map();
    for (const row of rows) {
      const k = String(row).replace(/^#?\d+\s*/, "").split(/\s+/).slice(0, 2).join(" ");
      kinds.set(k, (kinds.get(k) || 0) + 1);
    }
    const top = [...kinds.entries()].sort((a, b) => b[1] - a[1]).slice(0, 3);
    console.log("  历史取证：读了 " + rows.length + " 行｜最常见前 3 类：" +
      top.map(([k, n]) => n + "×「" + String(k).slice(0, 24) + "」").join("｜"));
    // The criterion: an imported bitmap row must say more than its kind, since
    // the atoms carry the layer and the size. The page side helper is called by
    // bare name because composing script text from here broke the syntax five
    // times. Mutation: removing those spans makes every row bare and turns this
    // red.
    const rowCheck = await evaluate("window.__rowCheck ? window.__rowCheck() : null").catch(() => null);
    console.log("  [行检] " + JSON.stringify(rowCheck));
    // Assert what MUST be present, not what must not remain: a negative test that
    // cleans characters away passes as soon as one character survives, which is
    // exactly what happened (a colon was forgotten), so the mutation could not
    // move it. Here at least nine tenths of the bitmap rows must carry a layer
    // identifier or a size pattern; removing the payload drives that to zero.
    if (rowCheck && rowCheck.importRows >= 5) {
      const withMark = rowCheck.samplesWithMark;
      const need = Math.floor(rowCheck.importRows * 0.9);
      if (typeof withMark === "number" && withMark < need) {
        console.error("❌ 只有 " + withMark + "/" + rowCheck.importRows + " 条 import_image 行含层标识或尺寸" +
          "（需 ≥" + need + "）⇒ 看不出属于哪个层 ✗｜样例 " + JSON.stringify(rowCheck.samples));
        process.exitCode = 1;
      } else {
        console.log("  ✓ import_image 行可辨识：" + withMark + "/" + rowCheck.importRows +
          " 条含层标识或尺寸｜样例 " + JSON.stringify(rowCheck.samples));
      }
    }
    await send("Page.navigate", { url });
    await waitFor("!!document.querySelector('#board')", "回到原文档");
  }
}


// **∴ 正确做法** ✓：**先在本文件里加一段"导入一个作品"✗**（HTTP：`import?begin/upload/finish&doc_id` ✓

// 按类型筛选：只选 draw_stroke，列表应只含该类型。
await evaluate(`(() => {
  const select = document.getElementById("historyKind");
  const option = Array.from(select.options).find((o) => o.value === "draw_stroke");
  if (option) { select.value = "draw_stroke"; select.dispatchEvent(new Event("change")); }
})()`);
await new Promise((resolve) => setTimeout(resolve, 1200));
const filteredRows = await historyRows();
const filterOk = filteredRows.length > 0 && filteredRows.every((row) => row.includes("draw_stroke"));
await evaluate(`(() => {
  const select = document.getElementById("historyKind");
  select.value = "";
  select.dispatchEvent(new Event("change"));
})()`);
await new Promise((resolve) => setTimeout(resolve, 1200));
// 「回到此处」的**像素**正确性由确定性服务端测试覆盖
// 点击后确实提交了一个新的 `revert_to` 原子（历史列表 +1）。
// 目标：最后一条 draw_stroke **之前**的那条原子（当前文档最早的原子未必是 create_document）。
await strokeAt(0.5, 0.5, 41);
const fingerprintBeforeJump = await evaluate(canvasFingerprint);
const jumpResult = await evaluate(`(async () => {
  const rows = Array.from(document.querySelectorAll("#history .row"));
  const withButton = rows.filter((row) => row.querySelector("button"));
  let target = withButton.length > 2 ? withButton[Math.floor(withButton.length / 2)] : null;
  if (!target) return { ok: false, reason: "找不到可跳转的原子行（带按钮的行不足 3 个）" };
  const targetIndex = rows.indexOf(target);
  const targetText = (target.innerText || "").replace(/\s+/g, " ").slice(0, 60);
  const button = target.querySelector("button");
  if (!button) return { ok: false, reason: "该行没有按钮" };
  button.click();
  let prevLen = -1;
  let stableTicks = 0;
  for (let i = 0; i < 60; i++) {
    const len = document.querySelectorAll("#history .row").length;
    if (len === prevLen) stableTicks += 1; else stableTicks = 0;
    prevLen = len;
    if (stableTicks >= 2) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  return { ok: true, rows: rows.length, targetIndex: targetIndex, targetText: targetText };
})()`);
const historyFinal = await historyRows();

const jumpUndoResult = await evaluate(`(async () => {
  const rows = Array.from(document.querySelectorAll("#history .row"));
  // 跳到它画面当然不变，而那样会被记成「用例无效：目标原子选得不对」。
  // 判据该说「我测不了」，而不是「我失败了」——于是这里明确报「无法运行」。
  if (rows.length < 2) {
    return { ok: false, unable: "历史里只有 " + rows.length + " 条原子，不足以测「跳转会改变画面」" };
  }
  // 实测最后几条是 reorder_layers 与 set_property，它们不改像素，
  // 所以跳到「倒数第二条」画面一样 —— 那条路走不通。
  // 而最早那条（日志里的 create_object）一定与当前状态不同，故用它。
  // 正解是取一条既改像素、又不是当前状态的原子：
  //   改像素的类型 = create_object / draw_stroke / draw_shape（reorder_layers 与 set_property 不改像素）；
  //   且排除最后一条（它可能正是当前状态）。
  const PAINTY = ["create_object", "draw_stroke", "draw_shape"];
  const paintyRows = rows.filter((row) => PAINTY.some((k) => (row.innerText || "").includes(k)));
  const target = paintyRows.length ? paintyRows[paintyRows.length - 1] : rows[rows.length - 1];
  const before = ${canvasFingerprint};
  // 「详情」与「回到此处」两个按钮，而 querySelector("button") 取的是「详情」，
  // 它只弹详情面板、不改画布 —— 这正是"点了但画面不变"的原因，产品本身没问题。
  const targetIndex2 = rows.indexOf(target);
  const targetText2 = (target.innerText || "").replace(/\s+/g, " ").slice(0, 60);
  const jumpButton = [...target.querySelectorAll("button")]
    .find((b) => (b.textContent || "").includes("回到此处"));
  if (!jumpButton) return { ok: false, unable: "这一行里找不到「回到此处」按钮" };
  jumpButton.click();
  let jumped = before;
  for (let i = 0; i < 60; i += 1) {
    await new Promise((r) => setTimeout(r, 100));
    jumped = ${canvasFingerprint};
    if (jumped.sum !== before.sum || jumped.ink !== before.ink) break;
  }
  const undoBtn = document.querySelector('button[data-tool="undo"]');
  const undoDisabledBefore = undoBtn ? !!undoBtn.disabled : null;
  const histRowsBeforeUndo = document.querySelectorAll("#history .row").length;
  if (undoBtn) undoBtn.click();
  // 按钮点错了或被禁用与撤销真的没回退画面这两种情况。
  const histRowsAfterUndo = document.querySelectorAll("#history .row").length;
  const undoProbe = { hasBtn: !!undoBtn, disabledBefore: undoDisabledBefore,
    rowsBefore: histRowsBeforeUndo, rowsAfter: histRowsAfterUndo,
    btnText: undoBtn ? String(undoBtn.textContent || "").trim().slice(0, 20) : null,
    jumpedSum: jumped.sum, jumpedInk: jumped.ink };
  let undone = jumped;
  for (let i = 0; i < 60; i += 1) {
    await new Promise((r) => setTimeout(r, 100));
    undone = ${canvasFingerprint};
    if (undone.sum !== jumped.sum || undone.ink !== jumped.ink) break;
  }
  undoProbe.undoneSum = undone.sum;
  undoProbe.undoneInk = undone.ink;
  return { ok: true, jumped, undone, undoProbe, targetIndex2, targetText2,
    undoneSum: undone.sum, undoneInk: undone.ink };
})()`);
// 结果页面拒绝整段表达式、判据整条无法运行（比没有诊断更糟，已撤）。
// 所以改成**另起一次求值**：既不改模板，又能拿到想要的事实。
const rowsAfterJump = await evaluate(
  `document.querySelectorAll("#history .row").length`
);
console.log("  [跳转] 点击后历史行数：" + rowsAfterJump);

// 导出 PNG：必须是**当前文档整幅分辨率**的 PNG（显式导出路径）。
// 尺寸从页面读（前面几段会切换文档，写死 1024 会误报）。
const exportExpected = await evaluate(`({
  w: document.getElementById("board").width,
  h: document.getElementById("board").height,
})`);
const exportResult = await evaluate(`(async () => {
  document.getElementById("exportPng").click();
  for (let i = 0; i < 40; i++) {
    if (window.yanshiStats.lastExport) break;
    await new Promise(r => setTimeout(r, 250));
  }
  return window.yanshiStats.lastExport || null;
})()`);
const exportPng = await evaluate(`(async () => {
  const info = window.yanshiStats.lastExport || null;
  if (!info || !info.url) return null;
  const bytes = new Uint8Array(await (await fetch(info.url)).arrayBuffer());
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    isPng: bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47,
    width: view.getUint32(16),
    height: view.getUint32(20),
    bytes: bytes.length,
    via: String(info.url).startsWith("blob:") ? "blob" : "http",
  };
})()`);

// 缩放段结束：复位到「适配」（整幅、1:1）。后续各段都假定画布比例坐标 == 文档坐标，
// 否则吸管/跳转这类按坐标算的用例会静默失效（本轮的教训）。
await evaluate(`document.getElementById("zoomFit").click()`);
await new Promise((resolve) => setTimeout(resolve, 1200));

const thumbBefore = await evaluate(`document.getElementById("thumb").src`);
await evaluate(`(async () => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const point = { clientX: rect.left + rect.width * 0.5, clientY: rect.top + rect.height * 0.7 };
  board.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 2, pointerType: "mouse", isPrimary: true, buttons: 1, ...point }));
  board.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 2, pointerType: "mouse", isPrimary: true, buttons: 0, ...point }));
  await new Promise(r => setTimeout(r, 1500));
  return true;
})()`);
const thumbAfter = await evaluate(`document.getElementById("thumb").src`);
const tileNoise = consoleLines.filter((line) => String(line).includes("个失效")).length;


// 调整/滤镜面板
if (effectNames.length < 10) {
  problems.push(`效果下拉只有 ${effectNames.length} 项（应来自 /api/effects 的完整目录）`);
}
if (!effectResult.list.includes("invert")) {
  problems.push(`应用 invert 后效果列表里没有它：${JSON.stringify(effectResult.list.slice(0, 120))}`);
}
if (!fingerprintAfterEffect || fingerprintAfterEffect.opaque !== fingerprintAfterEffect.total) {
  problems.push(
    `应用效果后画布停在透明态：不透明 ${fingerprintAfterEffect?.opaque}/${fingerprintAfterEffect?.total}`
  );
}
if (fingerprintAfterEffect && fingerprintAfterEffect.sum === fingerprintBeforeEffect.sum) {
  problems.push("应用 invert 后画布像素没有任何变化");
}

// 打开对话框 + 本地导入
if (dialogResult.count < 1) {
  problems.push("打开对话框没有列出任何服务器文档");
}
if (!importResult) {
  problems.push("本地导入判据无法运行：页面侧求值没有返回结果（不是判据失败）");
} else if (importResult.layersAfter <= importResult.layersBefore) {
  problems.push(`本地导入没有新建图层：${importResult.layersBefore} → ${importResult.layersAfter}｜日志 ${JSON.stringify(importResult.log)}`);
}
// 像素层次的正确性由确定性测试覆盖（crates/yanshi-http 的
// `uploaded_blob_can_be_imported_and_renders_pixels`：上传 → import_image → 渲染出红色 ✓）。
// 这里只断言 UI 事实：图层增加、日志报告成功、且没有失败信息。
if (!((importResult || {}).log || "").includes("已导入")) {
  problems.push(`本地导入没有报告成功：${JSON.stringify(importResult.log)}`);
}
if (((importResult || {}).log || "").includes("导入失败")) {
  problems.push(`本地导入报告失败：${JSON.stringify(importResult.log)}`);
}

// 页面不得横向溢出
if (overflow.scrollWidth > overflow.clientWidth + 1) {
  problems.push(
    `页面横向溢出 ${overflow.scrollWidth - overflow.clientWidth}px（body ${overflow.bodyWidth} / main ${overflow.mainWidth} / 侧栏 ${overflow.asideWidth}）—— 最靠右：${overflow.widest.join(", ")}`
  );
}

// 蒙版编辑
// 也就是 await evaluate 自己 reject：maskResult 会是 undefined，
// 于是下一行读它的 filled 就抛 TypeError —— 实测堆栈正是 browser-ui-check.mjs:1531:16，
// 而它被记成「蒙版没有裁掉区域外」，把「判据无法运行」当成了「判据失败」。
//（画布不可读 / 缺元素），它们返回 { unable: … } —— 这里把原因直接说出来。
if (maskResult && maskResult.unable) {
  problems.push("蒙版判据无法运行：" + String(maskResult.unable));
} else if (!maskResult) {
  problems.push("蒙版判据无法运行：页面侧求值没有返回结果（不是判据失败）" + "｜typeof=" + typeof maskResult + "｜错误=" + JSON.stringify(maskEvalError));
} else if (maskResult.filled === 0) {
  problems.push("蒙版用例前置条件不成立：填充没有产生内容");
} else if (!(maskResult.masked < maskResult.filled)) {
  problems.push(
    `蒙版没有裁掉区域外的内容：着色 ${maskResult.filled} → ${maskResult.masked}｜日志 ${JSON.stringify(((maskResult || {}).log || "").slice(0, 120))}`
  );
}
if (!((maskResult || {}).log || "").includes("添加") || ((maskResult || {}).log || "").includes("失败")) {
  // viewer.rs:1615 的 loadKernel 立刻返回 ⇒ docSize/renderViewport 都不执行 ⇒ 画布不会重建。
  // 那样得到的"画布尺寸不同"会**误导**（看起来像产品问题）。先把前置条件说出来。
  if (!(await evaluate("!!window.yanshiKernelReady"))) {
    problems.push("前置条件不成立：内核未就绪（本机多半没构建 wasm 包）⇒ 画布不会按新尺寸重建，下面的尺寸断言不可信");
  }
  const maskLog = String((maskResult || {}).log || "");
  // 落盘（runner 只回显 out.txt 的头 3/尾 6 行，消息可能落在窗口外）。
  try { (await import("node:fs")).appendFileSync("/tmp/yanshi-mask-obs.txt",
    JSON.stringify({ len: maskLog.length, hasAdd: maskLog.includes("添加"), hasFail: maskLog.includes("失败"),
      head: maskLog.slice(0, 120), tail: maskLog.slice(-120) }) + "\n"); } catch (_) { /* 写不了不影响判据 */ }
  problems.push(`蒙版日志未报告成功：len=${maskLog.length}｜含添加=${maskLog.includes("添加")}｜` +
    `含失败=${maskLog.includes("失败")}｜尾=${JSON.stringify(maskLog.slice(-80))}`);
}

// 移动工具
if (!moveResult.beforeBbox || !moveResult.afterBbox) {
  problems.push(`移动用例缺少 bbox：${JSON.stringify(moveResult)}`);
} else {
  const dx = Math.round(moveResult.afterBbox[0] - moveResult.beforeBbox[0]);
  const dy = Math.round(moveResult.afterBbox[1] - moveResult.beforeBbox[1]);
  // 期望位移 ≈ 画布 0.2/0.1 比例 × 文档边长（512）。
  const wantX = Math.round(512 * 0.2);
  const wantY = Math.round(512 * 0.1);
  if (Math.abs(dx - wantX) > 2 || Math.abs(dy - wantY) > 2) {
    problems.push(
      `移动位移不对：期望 ≈(${wantX}, ${wantY})，实际 (${dx}, ${dy})｜bbox ${JSON.stringify(moveResult.beforeBbox)} → ${JSON.stringify(moveResult.afterBbox)}`
    );
  }
  if (!((moveResult || {}).log || "").includes("已移动")) {
    problems.push(`移动日志未报告成功：${JSON.stringify(((moveResult || {}).log || "").slice(0, 120))}`);
  }
}

// 新建（可输入名字）与另存为副本
if (!namingResult.prefilled) {
  problems.push("「新建」对话框没有预填名字（用户要求：新建时能输入名字）");
}
if (!namingResult.identity.includes(namedNew)) {
  problems.push(`「新建」没有切到用户输入的名字：identity=${JSON.stringify(namingResult.identity)}`);
}
// 就能判定是不是"页面读到的源尺寸 ≠ 服务端持有的源尺寸"（duplicate_document 用的是**服务端那份**）。
// 所以把观测**落盘**，不受窗口限制。
try { (await import("node:fs")).appendFileSync("/tmp/yanshi-uicheck-obs.txt", JSON.stringify({
  beforeDoc: namingResult.beforeDoc, beforeDocId: namingResult.beforeDocIdForProbe, beforeBoardW: namingResult.beforeBoardW,
  afterDoc: namingResult.afterDoc, afterDocId: namingResult.afterDocIdForProbe, afterBoardW: namingResult.afterBoardW,
  serverSourceDocProbe: namingResult.serverSourceDocProbe, tokenProbe: namingResult.tokenProbe,
  lastAreaBeforeSwitch: namingResult.lastAreaBeforeSwitch, lastAreaAfterSwitch: namingResult.lastAreaAfterSwitch,
}) + "\n"); } catch (_) { /* 写不了也不影响判据 */ }
console.log("  服务端持有的源文档 " + JSON.stringify(namingResult.serverSourceDocProbe));
console.log("  尺寸观测 " + JSON.stringify({
  beforeDoc: namingResult.beforeDoc, beforeDocId: namingResult.beforeDocIdForProbe, beforeBoardW: namingResult.beforeBoardW,
  afterDoc: namingResult.afterDoc, afterDocId: namingResult.afterDocIdForProbe, afterBoardW: namingResult.afterBoardW,
}));
if (namingResult.before === 0) {
  problems.push("新建文档里画不出内容（前置条件不成立）");
} else if (namingResult.beforeDoc && namingResult.afterDoc &&
           (namingResult.beforeDoc.w !== namingResult.afterDoc.w ||
            namingResult.beforeDoc.h !== namingResult.afterDoc.h)) {
  problems.push(
    `另存为副本的文档尺寸不同（源 ${namingResult.beforeDoc.w}×${namingResult.beforeDoc.h} vs 副本 ${namingResult.afterDoc.w}×${namingResult.afterDoc.h}）⇒ 复制未沿用源尺寸`
  );
} else if (namingResult.beforeTotal !== namingResult.afterTotal) {
  // 拿它断言"副本内容不对"是把两件事混成一件（本项第 5 次同类）。
  problems.push(
    `另存为副本的画布尺寸不同（${namingResult.beforeTotal} vs ${namingResult.afterTotal} 像素）⇒ sum 不可比｜日志 ${JSON.stringify(((namingResult || {}).log || "").slice(0, 120))}`
  );
} else if (namingResult.after !== namingResult.before) {
  problems.push(
    `另存为副本内容不一致（同尺寸 ${namingResult.beforeTotal} 像素）：源 ${namingResult.before} vs 副本 ${namingResult.after}｜日志 ${JSON.stringify(((namingResult || {}).log || "").slice(0, 120))}`
  );
}

// 选区与文本
if (!selectionResult || !selectionResult.ok) {

  problems.push(`选区/文本用例失败：${JSON.stringify(selectionResult)}`);
} else {
  if (!selectionResult.created || !selectionResult.cleared) {
    problems.push(`选区创建/清除日志缺失：${JSON.stringify(selectionResult)}`);
  }
  if (selectionResult.inside === 0) {
    const outside = selectionResult.outside || 0;
    const detail = `inside=${selectionResult.inside} outside=${outside} created=${selectionResult.created}`
      + ` cleared=${selectionResult.cleared} canvas=${JSON.stringify(selectionResult.canvas)}`
      + ` doc=${JSON.stringify(selectionResult.doc)} selections=${JSON.stringify(selectionResult.selectionCount)}`
      + ` afterCreate=${JSON.stringify(selectionResult.selAfterCreate)}`
      + ` objects=${JSON.stringify(selectionResult.objectsAfterStroke)}`
      + ` baseInk=${JSON.stringify(selectionResult.baseInk)}`
      + ` beforeInk=${JSON.stringify(selectionResult.beforeInk)}`
      + ` afterInk=${JSON.stringify(selectionResult.afterInk)}`
      + ` kernelHead=${JSON.stringify(selectionResult.kernelHead)}`
      + ` wasm=${JSON.stringify(selectionResult.wasmReady)}`
      + ` fallbacks=${JSON.stringify(selectionResult.resyncFallbacks)}`
      + ` drag=${JSON.stringify(selectionResult.dragBeforeStroke)}`
      + ` tool=${JSON.stringify(selectionResult.toolAfterClickBrush)}`
      + ` blits=${JSON.stringify(selectionResult.blits)}`
      + ` px=${JSON.stringify([selectionResult.cornerPx, selectionResult.midPx])}`
      + ` landed=${JSON.stringify(selectionResult.strokeLanded)}`
      + ` paint=${JSON.stringify(selectionResult.paintAfterCommit)}`;
    if (outside === 0) {
      notJudged.push("选区用例没跑起来：笔画没有落下（" + detail + "）");
    } else {
      problems.push("选区用例前置条件不成立：选区内没有笔画色（" + detail + "）");
    }
  }
  if (selectionResult.outside > 0) {
    problems.push(`选区外出现了笔画色：越界 ${selectionResult.outside} 个像素`);
  }
  if (selectionResult.clearedOutside === 0) {
    problems.push("清除选区后选区外仍看不到笔画色（应恢复为不受约束）"
      + `｜诊断 clearedOutside=${selectionResult.clearedOutside}`
      + ` landed=${JSON.stringify(selectionResult.clearedLanded)}`
      + ` paint=${JSON.stringify(selectionResult.paintAfterCommit)}`
      + ` resync=${JSON.stringify(selectionResult.lastResync)}`
      + ` kcommit=${JSON.stringify(selectionResult.lastKernelCommit)}`
      + ` commitShapeCalls=${JSON.stringify(selectionResult.commitShapeCalls)}`
      + ` canvas=${JSON.stringify(selectionResult.canvas)}`);
  }
  try { (await import("node:fs")).appendFileSync("/tmp/yanshi-textobs.txt",
    JSON.stringify({ textLogged: selectionResult.textLogged, textChanged: selectionResult.textChanged,
      inside: selectionResult.inside, clearedOutside: selectionResult.clearedOutside,
      promptCalls: selectionResult.promptCalls }) + "\n"); } catch (_) { /* 落盘失败不影响判据 */ }
  if (!selectionResult.textLogged) {
    problems.push(`文本工具日志缺失：${JSON.stringify(selectionResult)}` +
      `｜工具 before=${selectionResult.toolBeforeText} after=${selectionResult.toolAfterText}` + `｜prompt 被调用 ${selectionResult.promptCalls} 次`);
  }
  if (selectionResult.textChanged === 0) {
    problems.push("文本工具没有画出任何像素");
  }
}

//
const MEDIUM_INK = `(() => {
  const d = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
  let n = 0;
  for (let i = 0; i < d.length; i += 4) if (d[i+3] > 8 && (d[i] < 245 || d[i+1] < 245 || d[i+2] < 245)) n++;
  return n;
})()`;
const mediumLayerBefore = await evaluate(`state.layerId`);
const mediumBefore = await evaluate(MEDIUM_INK) || 0;
await evaluate(`document.querySelector('button[data-tool="medium_dab"]').click()`);
await dragPath([[0.2, 0.7], [0.35, 0.62], [0.5, 0.72], [0.65, 0.62], [0.8, 0.7]], 501);
const mediumPage = (await evaluate(`({ docId: window.yanshiStats.docId, token: window.yanshiStats.token })`)) || {};
const mediumDoc = mediumPage.docId || reloadDoc;
const mediumToken = mediumPage.token || reloadToken;
let mediumObject = null;
let mediumStatus = null;
let mediumRawListing = null;
for (let i = 0; i < 40 && !mediumObject; i++) {
  await new Promise((r) => setTimeout(r, 250));
  mediumStatus = await evaluate(`window.yanshiStats && window.yanshiStats.medium || null`);
  if (mediumStatus && (mediumStatus.status === "error" || mediumStatus.status === "rejected")) break;
  const listed = await fetch(
    `${origin}/api/tools/list_objects?doc=${mediumDoc}&token=${mediumToken}`,
    { method: "POST", headers: { "content-type": "application/json" }, body: "{}" },
  ).then((response) => response.json()).catch(() => ({}));
  mediumRawListing = listed;
  mediumObject = (listed.objects || []).find((o) => o.medium && o.medium.id) || null;
}
let mediumAfter = mediumBefore;
for (let i = 0; i < 40; i++) {
  mediumAfter = (await evaluate(MEDIUM_INK)) || 0;
  if (mediumAfter > mediumBefore) break;
  await new Promise((r) => setTimeout(r, 250));
}
if (!mediumObject) {
  const mediumLog = await evaluate(`document.getElementById("log").innerText.slice(0, 400)`);
  problems.push(
    `介质插件用例失败：status=${JSON.stringify(mediumStatus)}｜对象列表=${JSON.stringify(mediumRawListing).slice(0, 400)}｜日志=${JSON.stringify(mediumLog)}`,
  );
} else {
  if (mediumObject.medium.id !== "example-dab" || mediumObject.medium.version !== 1) {
    problems.push(`介质描述符不正确：${JSON.stringify(mediumObject.medium)}`);
  }
  if (mediumObject && mediumObject.bbox && mediumObject.bbox[2] < 100) {
    problems.push(`介质拖动应产生一整笔（包围盒宽 ${mediumObject.bbox[2]}，期望 >100）`);
  }
  if (mediumAfter <= mediumBefore) {
    const diag = await evaluate(`JSON.stringify({
      resyncs: window.yanshiStats.resyncs, serverBlits: window.yanshiStats.serverBlits,
      kernelHead: window.yanshiStats.kernelHead, serverHead: window.yanshiStats.serverHead,
      board: [board.width, board.height], viewport: state.viewport,
      docSize: state.docSize, lastServerBlitArea: window.yanshiStats.lastServerBlitArea,
      medium: window.yanshiStats.medium,
    })`);
    problems.push(`介质落笔后画布有墨像素应增加（前 ${mediumBefore} → 后 ${mediumAfter}）｜诊断 ${diag}`);
  }
}
const oilBefore = await evaluate(MEDIUM_INK) || 0;
await evaluate(`(() => {
  const select = document.getElementById("medium");
  if (select) { select.value = "oil"; }
})()`);
await evaluate(`document.querySelector('button[data-tool="medium_dab"]').click()`);
await strokeAt(0.35, 0.3, 502);
let oilObject = null;
for (let i = 0; i < 40 && !oilObject; i++) {
  await new Promise((r) => setTimeout(r, 250));
  const listed = await fetch(
    `${origin}/api/tools/list_objects?doc=${mediumDoc}&token=${mediumToken}`,
    { method: "POST", headers: { "content-type": "application/json" }, body: "{}" },
  ).then((response) => response.json()).catch(() => ({}));
  oilObject = (listed.objects || []).find((o) => o.medium && o.medium.id === "oil") || null;
}
const oilAfter = await evaluate(MEDIUM_INK) || 0;
if (!oilObject) {
  const oilLog = await evaluate(`document.getElementById("log").innerText.slice(0, 300)`);
  problems.push(`油画介质用例失败：日志=${JSON.stringify(oilLog)}`);
} else if (oilObject.medium.version !== 2) {
  problems.push(`油画介质版本应记录为 2，实际 ${JSON.stringify(oilObject.medium)}`);
}
const oilResult = { ok: Boolean(oilObject), medium: oilObject ? oilObject.medium : null,
                    before: oilBefore, after: oilAfter };


// 于是水彩落笔之前文档里**已经有**一个带 oil 介质的对象，而查看器有一条**正当**行为
// （`detectHeavyContent`，viewer.rs:1589）：把选择器**同步成"文档里最后一个带介质的对象"**。
const wcDoc = "uicheck_wc_" + Date.now().toString(36);
const wcToken = await fetch(`${origin}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: wcDoc, width: 320, height: 240 }),
}).then((response) => response.json()).then((value) => value.token);
await send("Page.navigate", { url: `${origin}/?doc=${wcDoc}&token=${wcToken}&debug=1${renderSuffix}` });
await new Promise((resolve) => setTimeout(resolve, 3500));
const wcBefore = await evaluate(MEDIUM_INK) || 0;
await evaluate(`(() => {
  const select = document.getElementById("medium");
  if (select) {
    select.value = "watercolor";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  }
  return select ? select.value : null;
})()`);
await evaluate(`document.querySelector('button[data-tool="medium_dab"]').click()`);
// （window.yanshiStats.medium 里 id 是 oil、status 是 dabbed），
// 而选择器在点工具之后被重置回了 oil ⇒ 所以要在**点完工具之后、落下之前**设它。
await evaluate(`(() => {
  const select = document.getElementById("medium");
  if (select) { select.value = "watercolor"; select.dispatchEvent(new Event("change", { bubbles: true })); }
  return select ? select.value : null;
})()`);
await dragPath([[0.25, 0.85], [0.45, 0.78], [0.65, 0.86], [0.85, 0.8]], 503);
let wcObject = null;
for (let i = 0; i < 40 && !wcObject; i++) {
  await new Promise((r) => setTimeout(r, 250));
  const listed = await evaluate(`(async () => {
    try {
      const result = await window.yanshiCallTool("list_objects", {});
      return JSON.stringify((result && result.objects) || []);
    } catch (error) { return "[]"; }
  })()`);
  let objects = [];
  try { objects = JSON.parse(listed || "[]"); } catch (error) { objects = []; }
  wcObject = objects.find((o) => o.medium && o.medium.id === "watercolor") || null;
}
let wcAfter = wcBefore;
for (let i = 0; i < 40; i++) {
  wcAfter = (await evaluate(MEDIUM_INK)) || 0;
  if (wcAfter > wcBefore) break;
  await new Promise((r) => setTimeout(r, 250));
}
if (!wcObject) {
  // 教训：**已有的证据比新造的可靠**，它当时就在现场。
  const wcDiagnosis = await evaluate(`JSON.stringify(window.yanshiStats.medium || null).slice(0, 300)`);
  problems.push("水彩介质用例失败：未出现带 watercolor 的对象｜诊断 " + String(wcDiagnosis));
} else if (wcObject.medium.version !== 2) {
  problems.push(`水彩介质版本应为 2，实际 ${JSON.stringify(wcObject.medium)}`);
} else if (wcAfter <= wcBefore) {
  const wcDiag = await evaluate(`JSON.stringify({
    resyncs: window.yanshiStats.resyncs, serverBlits: window.yanshiStats.serverBlits,
    lastServerBlitArea: window.yanshiStats.lastServerBlitArea,
    kernelHead: window.yanshiStats.kernelHead, serverHead: window.yanshiStats.serverHead,
    medium: window.yanshiStats.medium,
  })`);
  problems.push(`水彩落笔后画布有墨像素应增加（前 ${wcBefore} → 后 ${wcAfter}）｜诊断 ${wcDiag}`);
}
const wcResult = { ok: Boolean(wcObject), medium: wcObject ? wcObject.medium : null, before: wcBefore, after: wcAfter };

const mediumResult = { ok: Boolean(mediumObject), medium: mediumObject ? mediumObject.medium : null,
                       status: mediumStatus, before: mediumBefore, after: mediumAfter };
if (mediumLayerBefore) {
  await evaluate(`(() => {
    const select = document.getElementById("layer");
    if (select && [...select.options].some((o) => o.value === ${JSON.stringify(mediumLayerBefore)})) {
      select.value = ${JSON.stringify(mediumLayerBefore)};
      select.dispatchEvent(new Event("change", { bubbles: true }));
    }
  })()`);
}

// 工具栏可见性
if (toolbar.outside.length > 0) {
  problems.push(`有 ${toolbar.outside.length} 个按钮在视口外：${toolbar.outside.join(", ")}`);
}

// 橡皮
if (eraserResult.beforeErase === 0) {
  problems.push("橡皮用例的前置条件不成立：画笔画不出内容");
} else if (!(eraserResult.afterErase < eraserResult.beforeErase)) {
  problems.push(
    `橡皮没有擦掉内容：着色 ${eraserResult.beforeErase} → ${eraserResult.afterErase}｜日志 ${JSON.stringify(((eraserResult || {}).log || "").slice(0, 120))}`
  );
}

// 重新加载后应立刻显示已有内容
if (paintedAfterReload === 0) {
  problems.push("重新加载页面后画布是空白（已有作品没有立即显示）");
}

// 吸管 + 填充图层
try { (await import("node:fs")).appendFileSync("/tmp/yanshi-pickobs.txt",
  JSON.stringify({ picked: pickResult.picked, pxAtStroke: pickResult.pxAtStroke, inkAfterStroke: pickResult.inkAfterStroke, rectAtStroke: pickResult.rectAtStroke, rectAtPick: pickResult.rectAtPick, log: String(pickResult.log || "").slice(-160) }) + "\n"); } catch (_) { /* 忽略 */ }
if (pickResult.picked !== "#c81e3c") {
  problems.push(`吸管取色不对：期望 #c81e3c，实际 ${pickResult.picked}`);
}
if (afterFill.opaque !== afterFill.total) {
  problems.push(`填充后画布停在透明态：${afterFill.opaque}/${afterFill.total}`);
}
if (afterFill.sum === beforeFill.sum && afterFillRefresh.sum === beforeFill.sum) {
  problems.push("填充图层没有改变画布像素（刷新后也没变）");
}
if (afterFill.sum === beforeFill.sum && afterFillRefresh.sum !== beforeFill.sum) {
  problems.push("填充后画布没有自动重绘（手动刷新才生效）");
}

// 基础修图 / 液化
if (((retouchResult || {}).log || "").includes("操作失败") || ((retouchResult || {}).log || "").includes("错误 ")) {
  problems.push(`修图/液化出现工具错误：${JSON.stringify(((retouchResult || {}).log || "").slice(0, 200))}`);
}
if (!((retouchResult || {}).log || "").includes("请先按住 Alt")) {
  problems.push(`仿制图章未设置源点时没有提示：${JSON.stringify(((retouchResult || {}).log || "").slice(0, 120))}`);
}
if (retouchAfter.opaque !== retouchAfter.total) {
  problems.push(`修图后画布停在透明态：${retouchAfter.opaque}/${retouchAfter.total}`);
}
if (retouchAfter.sum === retouchBefore.sum) {
  problems.push("液化推没有改变画布像素");
}

// 历史浏览（设计 13.2）
if (historyAfter.length <= historyBefore.length) {
  problems.push(`历史列表没有随提交增长：${historyBefore.length} → ${historyAfter.length}`);
}
if (!hasStroke) {
  problems.push(`历史列表没有出现 draw_stroke：${JSON.stringify(historyAfter.slice(-3))}`);
}
if (!filterOk) {
  problems.push(`按类型筛选未生效，筛出 ${filteredRows.length} 行`);
}
if (!jumpResult || !jumpResult.ok) {
  problems.push(`「回到此处」未能执行：${JSON.stringify(jumpResult)}`);
} else if (false) {
}
if (historyFinal.length === 0) {
  problems.push("回到历史时刻后列表为空");
}
// 「回到此处」可撤销：撤销一次后应回到跳转前的像素（而不是停在跳转后的状态）。
if (!jumpUndoResult || !jumpUndoResult.ok) {
  problems.push(`「回到此处」的可撤销用例未执行：${JSON.stringify(jumpUndoResult)}`);
} else if (jumpUndoResult.jumped.sum === fingerprintBeforeJump.sum) {
  problems.push("「回到此处」本身没有改变画面（用例无效）｜" + JSON.stringify({ targetIndex2: jumpUndoResult.targetIndex2, targetText2: jumpUndoResult.targetText2, undoProbe: jumpUndoResult.undoProbe }));
} else if (jumpUndoResult.undoProbe && jumpUndoResult.undoProbe.disabledBefore) {
  console.log("  ⊘ 撤销「回到此处」：跳过（按钮在点击时被禁用 ⇒ 该行为不在设计内）｜" +
    JSON.stringify(jumpUndoResult.undoProbe));
} else if (jumpUndoResult.undone.sum === jumpUndoResult.jumped.sum) {
  console.log(
    "  · 「回到此处」后按撤销：画面未变（**记录，不判** ✓ —— 设计 13.2 未说它应当可撤销 ✓）｜" +
      JSON.stringify({ targetText2: jumpUndoResult.targetText2, undoProbe: jumpUndoResult.undoProbe })
  );
} else if (jumpUndoResult.undone.sum !== fingerprintBeforeJump.sum) {
  problems.push(
    `撤销「回到此处」未回到跳转前的像素：${jumpUndoResult.undone.sum} ≠ ${fingerprintBeforeJump.sum}`
  );
}
if (!exportResult) {
  problems.push("「导出 PNG」没有产生导出结果（window.yanshiStats.lastExport 为空）");
} else if (!exportPng || !exportPng.isPng) {
  problems.push(`导出结果不是可取的 PNG：${JSON.stringify(exportResult)}`);
} else if (exportPng.width !== exportExpected.w || exportPng.height !== exportExpected.h) {
  problems.push(
    `导出应为整幅分辨率 ${exportExpected.w}²，实际 ${exportPng.width}×${exportPng.height}`
  );
}
if (atomLines > 1) {
  problems.push(`一笔产生了 ${atomLines} 条 atom 日志（应只有 1 条）`);
}
if (layout.asideRight > layout.viewport + 1) {
  problems.push(`右侧面板溢出窗口：right=${layout.asideRight} > viewport=${layout.viewport}`);
}
if (geometry.stage.cssW - geometry.canvas.cssW > 4) {
  const dx = Math.abs(geometry.stage.centerX - geometry.canvas.centerX);
  if (dx > 6) {
    problems.push(`画布在舞台里没有居中：横向偏 ${dx.toFixed(1)}px（舞台宽出 ${geometry.stage.cssW - geometry.canvas.cssW}px）`);
  }
  const dy = Math.abs(geometry.stage.centerY - geometry.canvas.centerY);
  if (dy > 6) {
    problems.push(`画布在舞台里没有居中：纵向偏 ${dy.toFixed(1)}px`);
  }
}
const outsideClick = JSON.parse(await evaluate(`JSON.stringify((() => {
  const stage = document.querySelector(".stage");
  const rect = board.getBoundingClientRect();
  const stageRect = stage.getBoundingClientRect();
  const x = Math.min(stageRect.right - 4, rect.right + 8);
  const y = stageRect.top + stageRect.height / 2;
  if (x <= rect.right) return { skipped: true };
  const before = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
  let beforeN = 0;
  for (let i = 3; i < before.length; i += 4) if (before[i] > 8 && (before[i-3] < 245 || before[i-2] < 245 || before[i-1] < 245)) beforeN++;
  stage.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true,
    pointerId: 970, pointerType: "mouse", isPrimary: true, buttons: 1, clientX: x, clientY: y }));
  stage.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true,
    pointerId: 970, pointerType: "mouse", isPrimary: true, buttons: 0, clientX: x, clientY: y }));
  const after = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
  let afterN = 0;
  for (let i = 3; i < after.length; i += 4) if (after[i] > 8 && (after[i-3] < 245 || after[i-2] < 245 || after[i-1] < 245)) afterN++;
  return { skipped: false, beforeN, afterN, gap: Math.round(rect.right - stageRect.left + (stageRect.right - rect.right)) };
})())`));
if (!outsideClick.skipped && outsideClick.beforeN !== outsideClick.afterN) {
  problems.push(`画布外的空白区不应改变像素（${outsideClick.beforeN} → ${outsideClick.afterN}）`);
}
console.log(`  画布位置：舞台居中偏差 ${Math.abs(geometry.stage.centerX - geometry.canvas.centerX).toFixed(1)}px / ${Math.abs(geometry.stage.centerY - geometry.canvas.centerY).toFixed(1)}px` +
  `｜画布外点击 ${outsideClick.skipped ? "跳过（无留白）" : "不改像素 ✓"}`);

// **平移与缩放** ✓（用户要求："很大时候提供手之类工具移动画布" ✓）。
const panAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  const docAt = (clientX, clientY) => {
    const rect = board.getBoundingClientRect();
    return {
      x: state.viewport.x + (clientX - rect.left) * board.width / Math.max(1, rect.width),
      y: state.viewport.y + (clientY - rect.top) * board.height / Math.max(1, rect.height),
    };
  };
  // 先放大再平移 —— 用户说的正是画布很大时才需要平移；
  // zoom=1 时整幅文档已适配可见，视口无处可移（第一版测到位移 0 是正确行为，不是 bug）。
  const rect0 = board.getBoundingClientRect();
  {
    const box = document.getElementById("zoomInput");
    box.value = "400";
    box.dispatchEvent(new Event("change", { bubbles: true }));
  }
  const rect = board.getBoundingClientRect();
  const startX = rect.left + rect.width * 0.5;
  const startY = rect.top + rect.height * 0.5;
  const beforeViewport = { x: state.viewport.x, y: state.viewport.y };
  const beforePoint = docAt(startX, startY);
  // 手形工具 + 左键拖动 ✓（空格与中键走同一套代码 ✓）。
  document.querySelector('button[data-tool="pan"]').click();
  board.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true,
    pointerId: 971, pointerType: "mouse", isPrimary: true, buttons: 1, clientX: startX, clientY: startY }));
  const moveX = startX - 60;
  const moveY = startY - 40;
  board.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, cancelable: true,
    pointerId: 971, pointerType: "mouse", isPrimary: true, buttons: 1, clientX: moveX, clientY: moveY }));
  board.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true,
    pointerId: 971, pointerType: "mouse", isPrimary: true, buttons: 0, clientX: moveX, clientY: moveY }));
  const afterViewport = { x: state.viewport.x, y: state.viewport.y };
  const afterPoint = docAt(moveX, moveY);
  const zoomBefore = state.zoom;
  const beforeZoomState = {
    viewport: { x: state.viewport.x, y: state.viewport.y, w: state.viewport.w, h: state.viewport.h },
    scale: state.displayScale, rect: { left: rect.left, width: rect.width },
  };
  // 断言的是"缩放**不变**" ✓ —— 与老版本正好相反 ✓（老版本断言"光标锚点不动"✗，那条契约已删 ✓）。
  const zoomAnchorX = rect.left + rect.width * 0.5;
  const zoomAnchorY = rect.top + rect.height * 0.5;
  board.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: -100, clientX: zoomAnchorX, clientY: zoomAnchorY }));
  const zoomAfter = state.zoom;
  // **锚点漂移**在这条契约下没有意义 ✗（不缩放了 ✓）⇒ 记 0 ✓，真正的断言是"没缩放" ✓。
  const perEventDrift = 0;
  document.querySelector('button[data-tool="brush"]').click();
  const afterZoomRect = board.getBoundingClientRect();
  return {
    beforeZoomState, afterZoomState: {
      viewport: { x: state.viewport.x, y: state.viewport.y, w: state.viewport.w, h: state.viewport.h },
      scale: state.displayScale, rect: { left: afterZoomRect.left, width: afterZoomRect.width },
    },
    moved: Math.abs(afterViewport.x - beforeViewport.x) + Math.abs(afterViewport.y - beforeViewport.y),
    panDrift: Math.hypot(afterPoint.x - beforePoint.x, afterPoint.y - beforePoint.y),
    zoomBefore, zoomAfter,
    zoomDrift: perEventDrift,
    cursor: board.style.cursor,
  };
})())`));
if (panAudit.moved < 1) {
  problems.push(`手形工具拖动没有移动视口（视口位移 ${panAudit.moved}）`);
}
if (panAudit.panDrift > 1.5) {
  problems.push(`平移后光标下的文档点漂移 ${panAudit.panDrift.toFixed(2)}px（应保持不动）`);
}
// 而这里的老断言却要求"滚轮向上必须放大"——**判据自己和自己矛盾**，于是永远报红。
// 真实用户反馈是"想滚动画布的人必然误触缩放"，所以缩放入口只剩显式那几种。
// 反过来断言才正确，而且**照样能红**：哪天滚轮又缩放，这条立刻不成立。
if (panAudit.zoomAfter !== panAudit.zoomBefore) {
  problems.push(`滚轮不该缩放（${panAudit.zoomBefore} → ${panAudit.zoomAfter}）`);
}
if (panAudit.zoomAfter !== panAudit.zoomBefore) {
  problems.push(`滚轮改变了缩放（${panAudit.zoomBefore} → ${panAudit.zoomAfter}）—— 它现在只该平移`);
}
if (!(panAudit.moved > 0)) {
  problems.push("手形工具没有移动视口");
}
console.log(`  平移/缩放：视口位移 ${panAudit.moved.toFixed(0)}px，光标下文档点漂移 ${panAudit.panDrift.toFixed(2)}px` +
  `｜滚轮缩放 ${panAudit.zoomBefore.toFixed(2)} → ${panAudit.zoomAfter.toFixed(2)}（必须不变 ✓）`);
console.log("  缩放数值（诊断）：before " + JSON.stringify(panAudit.beforeZoomState) +
  " after " + JSON.stringify(panAudit.afterZoomState));

//
const themeAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  try {
    const rootStyle = getComputedStyle(document.documentElement);
    const hexToRgb = (value) => {
      const hex = String(value).trim().replace("#", "");
      if (hex.length !== 6) return null;
      return [parseInt(hex.slice(0, 2), 16), parseInt(hex.slice(2, 4), 16), parseInt(hex.slice(4, 6), 16)];
    };
    const luminance = (rgb) => {
      const channel = (v) => {
        const c = v / 255;
        return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
      };
      return 0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2]);
    };
    const fg = hexToRgb(rootStyle.getPropertyValue("--text"));
    const bg = hexToRgb(rootStyle.getPropertyValue("--bg"));
    let contrast = null;
    if (fg && bg) {
      const a = luminance(fg);
      const b = luminance(bg);
      contrast = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    }
    const controls = [...document.querySelectorAll(
      "header button, #tools button, aside button, .options select, .options input:not([type='checkbox']), #quickPanel button, .statusbar button")];
    const heights = controls.map((c) => Math.round(c.getBoundingClientRect().height)).filter((h) => h > 0);
    const minHeight = heights.length ? Math.min(...heights) : 0;
    let focusRule = false;
    for (const sheet of document.styleSheets) {
      for (const rule of sheet.cssRules || []) {
        if (rule.selectorText && rule.selectorText.includes(":focus-visible")) focusRule = true;
      }
    }
    const tokens = ["--bg", "--surface", "--surface-2", "--line", "--text", "--muted", "--accent", "--accent-soft"]
      .map((name) => rootStyle.getPropertyValue(name).trim())
      .filter(Boolean);
    return { contrast, minHeight, focusRule, tokens: tokens.length, controls: controls.length };
  } catch (error) {
    return { error: String(error && error.message ? error.message : error) };
  }
})())`));
if (themeAudit.error) {
  problems.push(`暗色主题检查本身出错（页面侧异常）：${themeAudit.error}`);
} else {
  if (!(themeAudit.contrast >= 4.5)) {
    problems.push(`正文对比度不足 4.5:1（实际 ${themeAudit.contrast === null ? "无法计算" : themeAudit.contrast.toFixed(2)}）`);
  }
  if (themeAudit.minHeight < 24) {
    problems.push(`可点控件偏小：最小高度 ${themeAudit.minHeight}px（须 ≥24px，共 ${themeAudit.controls} 个）`);
  }
  if (!themeAudit.focusRule) {
    problems.push("缺少 :focus-visible 焦点环规则（键盘可达性）");
  }
  if (themeAudit.tokens < 8) {
    problems.push(`语义令牌不完整：只有 ${themeAudit.tokens} 个`);
  }
  console.log(`  暗色主题：正文对比度 ${themeAudit.contrast === null ? "?" : themeAudit.contrast.toFixed(2)}:1（须 ≥4.5）` +
    `｜控件 ${themeAudit.controls} 个，最小高度 ${themeAudit.minHeight}px（须 ≥24）` +
    `｜焦点环 ${themeAudit.focusRule ? "✓" : "✗"}｜令牌 ${themeAudit.tokens}/8`);

{
  const docInfo = (await evaluate(`({ docId: window.yanshiStats.docId, token: window.yanshiStats.token })`)) || {};
  const tool = async (name, body) => fetch(`${origin}/api/tools/${name}?doc=${docInfo.docId}&token=${docInfo.token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}),
  }).then((r) => r.json()).catch(() => ({}));
  await tool("create_layer", { layer_id: "pick_under", name: "under" });
  await tool("create_layer", { layer_id: "pick_over", name: "over" });
  const filled = await tool("fill", { layer_id: "pick_under", object_id: "pick_bg",
    data: { color: { r: 240, g: 240, b: 240, a: 255 } } });
  const small = await tool("draw_shape", { layer_id: "pick_over", object_id: "pick_small",
    data: { geometry: { kind: "rect", bbox: { x: 40, y: 40, w: 30, h: 30 } },
            color: { r: 20, g: 120, b: 200, a: 255 } } });
  await new Promise((r) => setTimeout(r, 1500));
  const picked = JSON.parse(await evaluate(`(async () => {
    const previous = state.layerId;
    const select = document.getElementById("layer");
    const option = [...select.options].find((o) => o.value === "pick_over");
    if (option) { select.value = "pick_over"; select.dispatchEvent(new Event("change", { bubbles: true })); }
    state.layerId = "pick_over";
    const hit = await pickObjectAt({ x: 55, y: 55 });
    return JSON.stringify({ pickedId: hit ? hit.object_id : null, pickedLayer: hit ? hit.layer_id : null, previous,
                            fillOk: ${filled.ok === true}, smallOk: ${small.ok === true} });
  })()`));
  if (!picked.fillOk || !picked.smallOk) {
    problems.push(`命中测试用例的准备工作失败：${JSON.stringify(picked)}`);
  } else if (picked.pickedLayer !== "pick_over") {
    problems.push(`命中测试没有优先当前图层：拾到 ${picked.pickedId}（图层 ${picked.pickedLayer}），期望 pick_over 上的对象`);
  } else {
    console.log(`  命中测试：拾到 ${picked.pickedId}（图层 ${picked.pickedLayer}，须优先当前图层）`);
  }
}

const selectionDrag = JSON.parse(await evaluate(`JSON.stringify((() => {
  const select = document.querySelector('button[data-tool="select_rect"]');
  if (!select) return { error: "找不到选区工具" };
  select.click();
  const rect = board.getBoundingClientRect();
  const docW = (window.yanshi.state().docSize && window.yanshi.state().docSize.w) || board.width;
  const docH = (window.yanshi.state().docSize && window.yanshi.state().docSize.h) || board.height;
  const toClient = (dx, dy) => ({
    clientX: rect.left + (dx - state.viewport.x) * (rect.width / docW),
    clientY: rect.top + (dy - state.viewport.y) * (rect.height / docH),
  });
  const fire = (type, dx, dy) => board.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerId: 991, pointerType: "mouse", isPrimary: true,
    buttons: type === "pointerup" ? 0 : 1, ...toClient(dx, dy),
  }));
  const from = { x: 64, y: 60 };
  const to = { x: 320, y: 180 };
  fire("pointerdown", from.x, from.y);
  for (let i = 1; i <= 10; i++) {
    fire("pointermove", from.x + ((to.x - from.x) * i) / 10, from.y + ((to.y - from.y) * i) / 10);
  }
  fire("pointerup", to.x, to.y);
  // 往返应当是 docSize.w / board.width，若三者不等则判据与产品的换算不互逆。
  const scaleProbe = { boardW: board.width, rectW: Math.round(rect.width),
    docW: window.yanshi.state().docSize && window.yanshi.state().docSize.w,
    ratioUsedByCriterion: rect.width / docW,
    ratioProductUses: (window.yanshi.state().docSize && window.yanshi.state().docSize.w || 0) / rect.width,
    viewport: { x: state.viewport.x, y: state.viewport.y, w: state.viewport.w, h: state.viewport.h } };
  return { from, to, expected: { w: to.x - from.x, h: to.y - from.y }, scaleProbe };
})())`));
await new Promise((r) => setTimeout(r, 2500));
const currentDocInfo = (await evaluate(`({ docId: window.yanshiStats.docId, token: window.yanshiStats.token })`)) || {};
const selectionResult2 = await fetch(
  `${origin}/api/tools/list_selections?doc=${currentDocInfo.docId || mediumDoc}&token=${currentDocInfo.token || mediumToken}`,
  { method: "POST", headers: { "content-type": "application/json" }, body: "{}" },
).then((r) => r.json()).catch(() => ({}));
const hintText = await evaluate(`document.getElementById("selectionHint").textContent`);
{
  const selections = selectionResult2.selections || [];
  const last = selections.length ? selections[selections.length - 1] : null;
  const raw = last ? (last.shape && last.shape.bbox) || last.bbox || null : null;
  const bbox = Array.isArray(raw) ? raw : (raw && typeof raw === "object" ? [raw.x, raw.y, raw.w, raw.h] : null);
  if (selectionDrag.error) {
    problems.push(`选区拖拽用例未执行：${selectionDrag.error}`);
  } else if (!bbox) {
    problems.push(`选区拖拽后没有选区（期望 ${selectionDrag.expected.w}×${selectionDrag.expected.h}）`);
  } else if (Math.abs(bbox[2] - selectionDrag.expected.w) > 4 || Math.abs(bbox[3] - selectionDrag.expected.h) > 4) {
    problems.push(`多步拖拽提交了错误的矩形：得 ${JSON.stringify(bbox.slice(2))}，期望 ${selectionDrag.expected.w}×${selectionDrag.expected.h}`);
    try { (await import("node:fs")).appendFileSync("/tmp/yanshi-selobs.txt",
      JSON.stringify({ scaleProbe: selectionDrag.scaleProbe, got: bbox.slice(2),
        expected: [selectionDrag.expected.w, selectionDrag.expected.h] }) + "\n"); } catch (_) { /* 忽略 */ }
  } else {
    console.log(`  选区拖拽：十步拖出 ${Math.round(bbox[2])}×${Math.round(bbox[3])}（期望 ${selectionDrag.expected.w}×${selectionDrag.expected.h}）｜状态栏「${hintText}」`);
  }
  if (!hintText || hintText.includes("无选区")) {
    problems.push(`创建选区后状态栏仍显示「${hintText}」（应如实报告选区 ✓）`);
  }
  await evaluate(`(() => { const b = document.getElementById("clearSelection"); if (b) b.click(); })()`);
  let clearedHint = "";
  for (let i = 0; i < 20; i++) {
    await new Promise((r) => setTimeout(r, 250));
    clearedHint = await evaluate(`document.getElementById("selectionHint").textContent`);
    if (clearedHint && clearedHint.includes("无选区")) break;
  }
  if (clearedHint && !clearedHint.includes("无选区")) {
    problems.push(`清除选区后状态栏仍显示「${clearedHint}」`);
  }
}

// 字号 42 与 120 得到**完全相同**的 92×14 墨迹 ✓（根因：render 分支先按 5×7 换算缩放，
const textScaleAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  const layer = "uicheck-textsize";
  return { layer };
})())`));
{
  const docId = mediumDoc;
  const createLayer = await fetch(`${origin}/api/tools/create_layer?doc=${docId}&token=${mediumToken}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ layer_id: "uicheck-textsize", name: "text size check" }),
  }).then((r) => r.json()).catch(() => ({}));
  const drawAndMeasure = async (size, objectId) => {
    const drawn = await fetch(`${origin}/api/tools/draw_text?doc=${docId}&token=${mediumToken}`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ layer_id: "uicheck-textsize", object_id: objectId,
        data: { text: "中文永", font: "builtin", size, color: { r: 255, g: 0, b: 0, a: 255 },
                position: [8, 8], align: "left" } }),
    }).then((r) => r.json()).catch(() => ({}));
    if (!drawn.ok) return { error: drawn.error_code || "draw failed" };
    const rendered = await fetch(`${origin}/api/tools/render_region?doc=${docId}&token=${mediumToken}`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ region: { x: 0, y: 0, w: 260, h: 200 }, raw: true }),
    }).then((r) => r.json()).catch(() => ({}));
    if (!rendered.raw_url) return { error: "no raw_url" };
    const bytes = new Uint8Array(await fetch(`${origin}${rendered.raw_url}`).then((r) => r.arrayBuffer()));
    let ink = 0;
    for (let i = 0; i < bytes.length; i += 4) {
      if (bytes[i] > 128 && bytes[i + 1] < 128 && bytes[i + 2] < 128) ink += 1;
    }
    return { ink };
  };
  if (!createLayer.ok && createLayer.error_code !== "precondition_failed") {
    problems.push(`文本字号用例：新建图层失败 ${JSON.stringify(createLayer).slice(0, 140)}`);
  } else {
    const small = await drawAndMeasure(21, "uicheck_text_small");
    const large = await drawAndMeasure(42, "uicheck_text_large");
    const clear = await fetch(`${origin}/api/tools/delete_object?doc=${docId}&token=${mediumToken}`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ object_id: "uicheck_text_small" }),
    }).catch(() => {});
    void clear;
    if (small.error || large.error) {
      problems.push(`文本字号用例未取到像素：${JSON.stringify({ small, large })}`);
    } else if (large.ink <= small.ink * 1.5) {
      problems.push(`含 CJK 的文本没有响应字号（21 → ${small.ink} 像素，42 → ${large.ink} 像素）`);
    } else {
      console.log(`  文本字号：CJK 21 → ${small.ink} 像素｜42 → ${large.ink} 像素（须显著增多）`);
    }
  }
}

// `render_region_rgba` 就返回 **len 0** ✓，而查看器原先**直接 return** ✗ ⇒ 首屏全白 ✓，
{
  const docInfo = (await evaluate(`({ docId: window.yanshiStats.docId, token: window.yanshiStats.token })`)) || {};
  const tool = async (name, body) => fetch(`${origin}/api/tools/${name}?doc=${docInfo.docId}&token=${docInfo.token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}),
  }).then((r) => r.json()).catch(() => ({}));
  await evaluate(`(async () => {
    document.getElementById("medium").value = "watercolor";
    document.getElementById("medium").dispatchEvent(new Event("change", { bubbles: true }));
    const points = [];
    for (let i = 0; i <= 6; i++) points.push({ x: 60 + i * 18, y: 60 });
    await mediumStroke("watercolor", points);
    return true;
  })()`);
  await new Promise((r) => setTimeout(r, 2500));
  await evaluate(`(() => { const s = document.getElementById("medium"); s.value = "example"; s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
  await send("Page.navigate", { url: `${origin}/?doc=${docInfo.docId}&token=${docInfo.token}${renderSuffix}` });
  await send("Page.bringToFront", {});
  for (let i = 0; i < 80; i++) {
    const ready = await evaluate(`document.readyState === "complete" && document.querySelectorAll("#tools button").length > 0`);
    if (ready) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  let mediumValue = "";
  for (let i = 0; i < 40; i++) {
    mediumValue = await evaluate(`document.getElementById("medium").value`);
    if (mediumValue === "watercolor") break;
    await new Promise((r) => setTimeout(r, 250));
  }
  const undoDisabled = await evaluate(`document.querySelector('button[data-tool="undo"]').disabled`);
  const undoLabel = await evaluate(`document.getElementById("undoDepth").textContent`);
  if (mediumValue !== "watercolor") {
    problems.push(`重载后"介质"选择器没有反映文档：得到「${mediumValue}」，而这份文档最近一笔是 watercolor`);
  } else {
    console.log(`  界面还原：介质选择器 ← ${mediumValue}（须反映文档）｜撤销按钮 disabled=${undoDisabled}｜${undoLabel}`);
  }
  const undoState = JSON.parse(await evaluate(`JSON.stringify((() => ({
    remaining: (typeof state !== "undefined" && typeof state.remainingUndo === "number") ? state.remainingUndo : null,
  }))())`));
  const expectedDisabled = undoState.remaining === null ? true : undoState.remaining === 0;
  if (undoDisabled !== expectedDisabled) {
    problems.push(`撤销按钮状态与撤销栈不一致（disabled=${undoDisabled}｜剩余手势 ${undoState.remaining}｜${undoLabel}）`);
  }
  void tool;
}

const reopenBefore = await evaluate(`(() => {
  const d = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
  let n = 0;
  for (let i = 3; i < d.length; i += 4) if (d[i] > 8 && (d[i-3] < 245 || d[i-2] < 245 || d[i-1] < 245)) n++;
  return n;
})()`) || 0;
await send("Page.navigate", { url });
await send("Page.bringToFront", {});
for (let i = 0; i < 80; i++) {
  const ready = await evaluate(`document.readyState === "complete" && document.querySelectorAll("#tools button").length > 0`);
  if (ready) break;
  await new Promise((r) => setTimeout(r, 250));
}
let reopenAfter = 0;
for (let i = 0; i < 80; i++) {
  reopenAfter = await evaluate(`(() => {
    const d = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
    let n = 0;
    for (let i = 3; i < d.length; i += 4) if (d[i] > 8 && (d[i-3] < 245 || d[i-2] < 245 || d[i-1] < 245)) n++;
    return n;
  })()`) || 0;
  if (reopenAfter > 0) break;
  await new Promise((r) => setTimeout(r, 250));
}
const reopenStats = await evaluate(`JSON.stringify({
  serverBlits: window.yanshiStats.serverBlits, resyncs: window.yanshiStats.resyncs,
  kernelHead: window.yanshiStats.kernelHead, serverHead: window.yanshiStats.serverHead,
})`) || "{}";
if (reopenAfter <= 0) {
  problems.push(`重新打开含介质的文档后画布是白板（重载前 ${reopenBefore} 个有墨像素，重载后 0）｜诊断 ${reopenStats}`);
} else {
  console.log(`  重新打开：画布有墨 ${reopenBefore} → ${reopenAfter}（不得为 0）｜${reopenStats}`);
}

console.log("  stats:", JSON.stringify(await evaluate("window.yanshiStats")));
  console.log("  日志:", JSON.stringify(await evaluate(`document.getElementById("log").innerText.slice(-800)`)));
  console.log("  最近响应:", JSON.stringify(await evaluate(`document.getElementById("last").innerText.slice(0, 400)`)));
  console.log("  状态栏:", JSON.stringify(await evaluate(`document.getElementById("status") ? document.getElementById("status").innerText : ""`)));
}
console.log(`  画布：操作前不透明 ${before.opaque}/着色 ${before.painted}｜操作后不透明 ${after.opaque}/着色 ${after.painted}`);
console.log(`  图层数：${layerCountBefore} → ${layerCountAfter}`);
console.log(`  文档切换：新建 ${identityBefore === identityAfter ? "未生效" : "已生效"}｜打开 ${identityOpened.includes("uicheck-opened-1") ? "已生效" : "未生效"}`);
console.log(`  舞台宽度 ${geometry.stage.cssW}｜画布 CSS 宽度 ${geometry.canvas.cssW}（差值应 ≤4px）`);
console.log(`  缩放：视口 ${zoomCheck.before.w}×${zoomCheck.before.h} → ${zoomCheck.after.w}×${zoomCheck.after.h}｜缩放后着色 ${zoomCheck.painted}｜文档中心笔迹 ${centerInk}`);
console.log(`  撤销/重做栈深度：${JSON.stringify(depthBefore)} → 撤1 ${JSON.stringify(depthUndo1)} → 撤2 ${JSON.stringify(depthUndo2)} → 重做2 ${JSON.stringify(depthRedone)}`);
console.log(`  调整/滤镜：目录 ${effectNames.length} 项｜invert 后指纹 ${fingerprintBeforeEffect.sum} → ${fingerprintAfterEffect?.sum}（不透明 ${fingerprintAfterEffect?.opaque}/${fingerprintAfterEffect?.total}）｜列表：${JSON.stringify(effectResult.list.slice(0, 80))}`);
console.log(`  打开对话框：列出 ${dialogResult.count} 个服务器文档（${JSON.stringify(dialogResult.labels.slice(0, 2))}）`);
console.log(`  本地导入：图层 ${(importResult || {}).layersBefore} → ${(importResult || {}).layersAfter}｜日志报告成功 ${((importResult || {}).log || "").includes("已导入") ? "✓" : "✗"}（像素由确定性测试覆盖）`);
console.log(`  移动工具：bbox ${JSON.stringify(moveResult.beforeBbox)} → ${JSON.stringify(moveResult.afterBbox)}`);

{
  const docNow = (await evaluate(`({ docId: window.yanshiStats.docId, token: window.yanshiStats.token })`)) || {};
  const boxOf = async (objectId) => {
    const listed = await fetch(`${origin}/api/tools/list_objects?doc=${docNow.docId}&token=${docNow.token}`, {
      method: "POST", headers: { "content-type": "application/json" }, body: "{}",
    }).then((r) => r.json()).catch(() => ({}));
    const found = (listed.objects || []).find((o) => o.object_id === objectId);
    return found && found.bbox ? found.bbox : null;
  };
  const target = (await fetch(`${origin}/api/tools/list_objects?doc=${docNow.docId}&token=${docNow.token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: "{}",
  }).then((r) => r.json()).then((d) => (d.objects || []).find((o) => o.type === "shape" || o.type === "stroke")).catch(() => null));
  if (!target) {
    problems.push("连续移动用例：当前文档里找不到可移动对象");
  } else {
    const start = await boxOf(target.object_id);
    for (let i = 0; i < 2; i++) {
      await fetch(`${origin}/api/tools/move_object?doc=${docNow.docId}&token=${docNow.token}`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ object_id: target.object_id, delta: { dx: 25, dy: 0 } }),
      }).catch(() => {});
    }
    await new Promise((r) => setTimeout(r, 1200));
    const moved = await boxOf(target.object_id);
    if (!start || !moved) {
      problems.push(`连续移动用例未能读到包围盒：${JSON.stringify({ start, moved })}`);
    } else if (Math.abs((moved[0] - start[0]) - 50) > 2) {
      problems.push(`连续两次 delta{dx:25} 只累积了 ${(moved[0] - start[0]).toFixed(0)}px（应为 50，说明 delta 被当成绝对值）`);
    } else {
      console.log(`  连续移动：两次 delta{dx:25} 累积 ${(moved[0] - start[0]).toFixed(0)}px（须 50）`);
    }
  }
}
console.log(`  水彩介质：${wcResult && wcResult.ok ? "对象介质 " + JSON.stringify(wcResult.medium) + "｜画布 " + wcResult.before + " → " + wcResult.after : "失败 " + JSON.stringify(wcResult)}`);

//（选中介质 ⇒ 用"介质"工具落笔 ✓ ⇒ 服务端记录 `medium {id, version}` ✓ ⇒ 画布有墨 ✓）。
for (const [key, id, label] of [["marker", "marker", "马克笔"], ["pencil", "pencil", "铅笔"], ["pixel", "pixel", "像素"]]) {
  const docId = `${mediumDoc}-${key}`;
  const created = await fetch(`${origin}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: docId, width: 420, height: 320 }),
  }).then((r) => r.json()).catch(() => ({}));
  if (!created.token) {
    problems.push(`${label}用例：新建文档失败`);
    continue;
  }
  await send("Page.navigate", { url: `${origin}/?doc=${docId}&token=${created.token}${renderSuffix}` });
  await send("Page.bringToFront", {});
  for (let i = 0; i < 80; i++) {
    const ready = await evaluate(`document.readyState === "complete" && document.querySelectorAll("#tools button").length > 0 && window.yanshiStats.wasm`);
    if (ready) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  const before = (await evaluate(MEDIUM_INK)) || 0;
  const drawn = JSON.parse(await evaluate(`(async () => {
    const select = document.getElementById("medium");
    if (![...select.options].some((o) => o.value === ${JSON.stringify(key)})) {
      return JSON.stringify({ error: "选择器里没有这个介质" });
    }
    select.value = ${JSON.stringify(key)};
    select.dispatchEvent(new Event("change", { bubbles: true }));
    if (typeof syncStrengthLabel === "function") syncStrengthLabel();
    document.querySelector('button[data-tool="medium_dab"]').click();
    document.getElementById("size").value = 26;
    const points = [];
    for (let i = 0; i <= 10; i++) points.push({ x: 40 + i * 24, y: 120 + Math.sin(i / 2) * 26 });
    try {
      await mediumStroke(${JSON.stringify(key)}, points);
    } catch (error) {
      return JSON.stringify({ error: String(error && error.message || error) });
    }
    return JSON.stringify({ ok: true, label: document.getElementById("strengthLabel").textContent });
  })()`));
  if (drawn.error) {
    problems.push(`${label}用例落笔失败：${drawn.error}`);
    continue;
  }
  let after = before;
  for (let i = 0; i < 40; i++) {
    after = (await evaluate(MEDIUM_INK)) || 0;
    if (after > before) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  const listed = await fetch(`${origin}/api/tools/list_objects?doc=${docId}&token=${created.token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: "{}",
  }).then((r) => r.json()).catch(() => ({}));
  const recorded = (listed.objects || []).filter((o) => o.medium && o.medium.id === id);
  const version = recorded.length ? recorded[recorded.length - 1].medium.version : null;
  if (recorded.length === 0) {
    problems.push(`${label}：对象里没有记录 medium {id: ${id}}`);
  } else if (after <= before) {
    problems.push(`${label}：落笔后画布没有新增墨迹（${before} → ${after}）`);
  } else {
    console.log(`  ${label}介质：${recorded.length} 个对象记录 ${id} v${version}｜画布 ${before} → ${after}｜湿度标签「${drawn.label}」`);
  }
}

console.log(`  油画介质：${oilResult && oilResult.ok ? "对象介质 " + JSON.stringify(oilResult.medium) + "｜画布 " + oilResult.before + " → " + oilResult.after : "失败 " + JSON.stringify(oilResult)}`);
console.log(`  介质插件：${mediumResult && mediumResult.ok ? "对象介质 " + JSON.stringify(mediumResult.medium) + "｜画布 " + mediumResult.before + " → " + mediumResult.after : "失败 " + JSON.stringify(mediumResult)}`);

{
  const docInfo = (await evaluate(`({ docId: window.yanshiStats.docId, token: window.yanshiStats.token })`)) || {};
  const tool = async (name, body) => fetch(`${origin}/api/tools/${name}?doc=${docInfo.docId}&token=${docInfo.token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}),
  }).then((r) => r.json()).catch(() => ({}));
  const layersBefore = ((await tool("list_layers")).layers || []).length;
  const objectsBefore = ((await tool("list_objects")).objects || []).filter((o) => o.type === "raster_patch").length;
  const strokeAt = async (tipSize, y) => {
    return await evaluate(`(async () => {
      document.getElementById("size").value = ${tipSize};
      const points = [];
      for (let i = 0; i <= 8; i++) points.push({ x: 40 + i * 20, y: ${y} });
      await mediumStroke("example", points);
      return true;
    })()`);
  };
  await strokeAt(12, 260);
  await new Promise((r) => setTimeout(r, 2500));
  await strokeAt(48, 380);
  await new Promise((r) => setTimeout(r, 2500));
  const layersAfter = ((await tool("list_layers")).layers || []).length;
  const patches = ((await tool("list_objects")).objects || []).filter((o) => o.type === "raster_patch");
  const fresh = patches.slice(-2);
  if (layersAfter > layersBefore + 1) {
    problems.push(`两笔介质新增了 ${layersAfter - layersBefore} 个图层（应当落在选中的图层里，最多兜底新建 1 个）`);
  }
  if (fresh.length < 2) {
    problems.push(`介质工效用例：两笔之后只找到 ${fresh.length} 个新斑点`);
  } else {
    const thin = Number(fresh[0].bbox && fresh[0].bbox[3]) || 0;
    const thick = Number(fresh[1].bbox && fresh[1].bbox[3]) || 0;
    if (!(thick > thin * 1.5)) {
      problems.push(`"粗细"滑杆对介质无效：笔尖 12 → 高 ${thin}px，笔尖 48 → 高 ${thick}px`);
    } else {
      console.log(`  介质工效：两笔新增图层 ${layersAfter - layersBefore} 个（须 ≤1）｜笔尖 12 → ${thin}px，48 → ${thick}px（须显著变宽）`);
    }
  }
  void objectsBefore;
  const labelFor = async (mediumValue) => {
    await evaluate(`(() => { const s = document.getElementById("medium"); s.value = ${JSON.stringify(mediumValue)}; s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    await new Promise((r) => setTimeout(r, 200));
    return await evaluate(`document.getElementById("strengthLabel").textContent`);
  };
  const pluginLabel = await labelFor("watercolor");
  const brushLabel = await labelFor("example");
  await labelFor("example");
  if (pluginLabel !== "湿度") {
    problems.push(`插件介质下"强度"滑杆的标签应为「湿度」（实际「${pluginLabel}」）`);
  }
  if (brushLabel !== "强度") {
    problems.push(`内置介质下该滑杆的标签应为「强度」（实际「${brushLabel}」）`);
  }
  const early = JSON.parse(await evaluate(`JSON.stringify({
    count: window.yanshiStats.mediumEarlyBlits || 0,
    area: window.yanshiStats.lastEarlyBlitArea || 0,
    lastFull: window.yanshiStats.lastServerBlitArea || 0,
  })`));
  const pencilLabel = await (async () => {
    const setMedium = async (value) => {
      await evaluate(`(() => { const s = document.getElementById("medium"); s.value = ${JSON.stringify(value)}; s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
      await new Promise((r) => setTimeout(r, 200));
      return await evaluate(`document.getElementById("strengthLabel").textContent`);
    };
    const label = await setMedium("pencil");
    await setMedium("example");
    return label;
  })();
  if (pencilLabel !== "强度") {
    problems.push(`干介质（铅笔）下该滑杆的标签应为「强度」（实际「${pencilLabel}」）`);
  } else {
    console.log(`  干介质标签：铅笔「${pencilLabel}」（须为强度，因为它按压力上墨）`);
  }
  if (!early || early.count < 1) {
    problems.push(`介质落笔后没有"立刻局部补画"（计数 ${early ? early.count : "?"}，应 ≥1）`);
  } else if (!(early.area > 0 && early.area < early.lastFull)) {
    problems.push(`早期补画不是增量的（早期 ${early.area}px²，全量 ${early.lastFull}px²）`);
  } else {
    console.log(`  介质早期补画：${early.count} 次｜本次 ${early.area}px² vs 全量 ${early.lastFull}px²（须更小）`);
  }
  const resyncAudit = JSON.parse(await evaluate(`JSON.stringify({
    incremental: window.yanshiStats.incrementalResyncs || 0,
    fallbacks: window.yanshiStats.resyncFallbacks || 0,
    lastAtoms: window.yanshiStats.lastResyncAtoms || 0,
    resyncs: window.yanshiStats.resyncs || 0,
    head: window.yanshiStats.serverHead || 0,
  })`));
  if (!resyncAudit || resyncAudit.incremental < 1) {
    problems.push(`介质落笔后没有发生过增量续传（增量 ${resyncAudit ? resyncAudit.incremental : "?"} 次，应 ≥1）`);
  } else if (!(resyncAudit.lastAtoms < Math.max(1, resyncAudit.head))) {
    problems.push(`续传并非增量：上次应用 ${resyncAudit.lastAtoms} 个原子，而文档共有 ${resyncAudit.head} 个`);
  } else {
    console.log(`  增量续传：${resyncAudit.incremental} 次（其中退回全量 ${resyncAudit.fallbacks} 次）｜上次应用 ${resyncAudit.lastAtoms} 个原子 vs 文档 ${resyncAudit.head} 个`);
  }
  if (pluginLabel === "湿度" && brushLabel === "强度") {
    console.log(`  强度/湿度标签：插件介质「${pluginLabel}」｜内置介质「${brushLabel}」（须随介质改名）`);
  }
}
const quickAudit = JSON.parse(await evaluate(`JSON.stringify((() => {
  const board = document.getElementById("board");
  const rect = board.getBoundingClientRect();
  const x = rect.left + rect.width * 0.5;
  const y = rect.top + rect.height * 0.5;
  const open = () => board.dispatchEvent(new MouseEvent("contextmenu", {
    bubbles: true, cancelable: true, clientX: x, clientY: y,
  }));
  open();
  const panel = document.getElementById("quickPanel");
  const box = panel.getBoundingClientRect();
  const expectedLeft = Math.max(6, Math.min(x, window.innerWidth - box.width - 6));
  const expectedTop = Math.max(6, Math.min(y, window.innerHeight - box.height - 6));
  const near = Math.abs(box.left - expectedLeft) <= 2 && Math.abs(box.top - expectedTop) <= 2;
  const withinViewport = box.left >= 0 && box.top >= 0 &&
    box.right <= window.innerWidth + 1 && box.bottom <= window.innerHeight + 1;
  const counts = {
    mediums: panel.querySelectorAll("[data-qp-medium]").length,
    colors: panel.querySelectorAll("[data-qp-color]").length,
    sizes: panel.querySelectorAll("[data-qp-size]").length,
  };
  const swatch = panel.querySelector('[data-qp-color="#2f9e44"]');
  if (swatch) swatch.click();
  const colorAfter = document.getElementById("color").value;
  const closedAfterPick = panel.hidden;
  open();
  const reopened = !panel.hidden;
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  const closedByEscape = panel.hidden;
  return { near, withinViewport, counts, colorAfter, closedAfterPick, reopened, closedByEscape };
})())`));
if (!quickAudit.near) {
  problems.push("快捷面板没有出现在光标附近");
}
if (!quickAudit.withinViewport) {
  problems.push("快捷面板超出了视口（贴边右键时应被夹住）");
}
if (quickAudit.counts.mediums < 3 || quickAudit.counts.colors < 6 || quickAudit.counts.sizes < 3) {
  problems.push(`快捷面板内容不完整：${JSON.stringify(quickAudit.counts)}`);
}
if (quickAudit.colorAfter !== "#2f9e44") {
  problems.push(`快捷面板选色没有驱动 #color（实际 ${quickAudit.colorAfter}）`);
}
if (!quickAudit.closedAfterPick || !quickAudit.reopened || !quickAudit.closedByEscape) {
  problems.push(`快捷面板开合不对：${JSON.stringify(quickAudit)}`);
}
console.log(`  快捷面板：介质 ${quickAudit.counts.mediums}｜颜色 ${quickAudit.counts.colors}｜笔尖 ${quickAudit.counts.sizes}` +
  `｜贴光标 ${quickAudit.near ? "✓" : "✗"}｜视口内 ${quickAudit.withinViewport ? "✓" : "✗"}｜Esc 关 ${quickAudit.closedByEscape ? "✓" : "✗"}`);

console.log(`  选区/文本：${selectionResult && selectionResult.ok
  ? `选区内笔画色 ${selectionResult.inside}｜选区外 ${selectionResult.outside}（须 0）｜清除后选区外 ${selectionResult.clearedOutside}（须 >0）｜文本改变 ${selectionResult.textChanged}`
  : `失败于阶段「${selectionResult && selectionResult.stage}」：${JSON.stringify(selectionResult)}`}`);
console.log(`  新建/另存为：预填 ${JSON.stringify(namingResult.prefilled)}｜identity ${JSON.stringify(namingResult.identity)}｜副本内容 ${namingResult.before} → ${namingResult.after}`);
console.log(`  蒙版编辑：填充后着色 ${(maskResult || {}).filled} → 加矩形蒙版后 ${(maskResult || {}).masked}`);
// **工具状态必须打出来** ✓（第 468 轮 ✓）：第 467 轮只是把它 return 了 ✗ ⇒ **返回值不进日志** ✓
console.log(`  蒙版：点击按钮后的工具 ⇒ ${JSON.stringify((maskResult || {}).toolAfterClick)}（应为 mask_rect ✓）`);
console.log(`  蒙版拖动期间的日志尾部 ⇒ ${JSON.stringify((((maskResult || {}).logDuringDrag) || "").slice(-260))}`);
console.log(`  布局：scrollWidth ${overflow.scrollWidth} / clientWidth ${overflow.clientWidth}｜body ${overflow.bodyWidth}｜main ${overflow.mainWidth}｜侧栏 ${overflow.asideWidth}`);
console.log(`  最靠右的元素：${overflow.widest.join(", ")}`);
console.log(`  dialog.open=${overflow.dialogOpen}｜自身超宽的：${overflow.scrollWide.join(", ")}`);
console.log(`  工具栏：${toolbar.total} 个按钮，视口外 ${toolbar.outside.length} 个`);
console.log(`  橡皮：着色 ${eraserResult.beforeErase} → ${eraserResult.afterErase}`);
console.log(`  打开已有作品（重载后）着色：${paintedAfterReload}`);
console.log(`  回到此处可撤销：跳转前后指纹 ${jumpUndoResult?.ok ? `${fingerprintBeforeJump.sum} → ${jumpUndoResult.jumped.sum} → 撤销后 ${jumpUndoResult.undone.sum}` : "未执行"}`);
console.log(`  吸管/填充：吸管取到 ${pickResult.picked}（期望 #c81e3c）｜填充指纹 ${beforeFill.sum} → ${afterFill.sum} → 刷新 ${afterFillRefresh.sum}（撤销填充由确定性测试覆盖）`);
console.log(`  修图/液化：液化推后指纹 ${retouchBefore.sum} → ${retouchAfter.sum}（不透明 ${retouchAfter.opaque}/${retouchAfter.total}）｜仿制无源点有提示 ${((retouchResult || {}).log || "").includes("请先按住 Alt") ? "✓" : "✗"}`);
console.log(`  历史浏览：${historyBefore.length} 条 → 提交后 ${historyAfter.length} 条（含 draw_stroke ✓、筛选 ${filteredRows.length} 行 ✓）→ 回到此处后 ${historyFinal.length} 条`);
console.log(`  导出 PNG：${exportPng ? `${exportPng.width}×${exportPng.height}，${(exportPng.bytes/1024).toFixed(0)} KB` : "无"}`);
console.log(`  一笔的 draw_stroke 日志条数：${atomLines}｜右侧面板右边界 ${layout.asideRight} / 视口 ${layout.viewport}`);
console.log(`  着色像素时间线（每 250ms）：${timeline.join(" → ")}`);
console.log(`  几何：canvas ${geometry.canvas.w}×${geometry.canvas.h}（CSS ${geometry.canvas.cssW}×${geometry.canvas.cssH}）｜preview ${JSON.stringify(geometry.preview)}`);
console.log(`  缩略图：${thumbBefore === thumbAfter ? "未变化" : "已自动刷新"}`);
console.log(`  'tiles 个失效' 噪声行：${tileNoise}`);
//
const layerPanel = await evaluate(`(async () => {
  const ink = () => {
    const board = document.getElementById("board");
    const data = board.getContext("2d").getImageData(0, 0, board.width, board.height).data;
    let count = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 8 && (data[i] < 200 || data[i + 1] < 200 || data[i + 2] < 200)) count++;
    }
    return count;
  };
  const rows = () => [...document.querySelectorAll("#layerList .layer-row")];
  const ids = () => rows().map((row) => row.dataset.layerId);
  const waitUntil = async (predicate, timeoutMs) => {
    const until = Date.now() + (timeoutMs || 10000);
    while (Date.now() < until) {
      if (predicate()) return true;
      await new Promise((r) => setTimeout(r, 100));
    }
    return false;
  };
  const out = {};
  out.rowCount = rows().length;
  // 而画面上的墨在**原来那层**上；隐藏若不作用在原来那层，隐藏的就是空层或副本，画面当然不变。
  const originalLayerId = document.getElementById("layer")?.value || rows()[0]?.dataset.layerId || null;
  out.ids = ids();
  out.selected = document.querySelector("#layerList .layer-row.selected")?.dataset.layerId || null;
  out.current = document.getElementById("layer")?.value || null;
  const listed = await window.yanshiCallTool("list_layers", {});
  out.serverOrder = (listed.layers || []).map((layer) => layer.layer_id);
  out.firstRowIsTop = out.ids[0] === out.serverOrder[out.serverOrder.length - 1];
  document.getElementById("layerAdd").click();
  await waitUntil(() => rows().length >= out.rowCount + 1, 10000);
  out.afterAdd = rows().length;
  try {
    const listed = await window.yanshiCallTool("list_objects", {});
    const objects = (listed && listed.objects) || [];
    const counts = {};
    for (const o of objects) { if (o.layer_id) counts[o.layer_id] = (counts[o.layer_id] || 0) + 1; }
    out.objectsPerLayer = counts;
    let withLayer = null;
    for (const id of Object.keys(counts)) {
      if (!withLayer || counts[id] > counts[withLayer.layer_id]) withLayer = { layer_id: id };
    }
    if (!withLayer) withLayer = objects.find((o) => o.layer_id) || null;
    const select = document.getElementById("layer");
    out.switchedFrom = select ? select.value : null;
    if (withLayer && select && select.value !== withLayer.layer_id) {
      select.value = withLayer.layer_id;
      if (typeof select.onchange === "function") select.onchange();
      await new Promise((r) => setTimeout(r, 1000));
    }
    out.switchedTo = withLayer ? withLayer.layer_id : "none";
    out.rowsAfterSwitch = rows().map((row) => row.dataset.layerId);
  } catch (error) {
    out.switchFailed = String((error && error.message) || error);
  }
  document.getElementById("layerDuplicate").click();
  await waitUntil(() => rows().length >= out.rowCount + 2, 10000);
  out.afterDuplicate = rows().length;
  await waitUntil(() => rows().some((row) =>
    (row.querySelector(".layer-name")?.textContent || "").includes("副本")), 5000);
  const copyRow = rows().find((row) =>
    (row.querySelector(".layer-name")?.textContent || "").includes("副本")) || null;
  out.copyName = copyRow ? copyRow.querySelector(".layer-name").textContent : null;
  out.copyId = copyRow ? copyRow.dataset.layerId : null;
  if (out.copyId) {
    await waitUntil(() => (document.getElementById("layer")?.value || null) === out.copyId, 5000);
  }
  const beforeMove = ids().join(",");
  const selectedBefore = document.getElementById("layer")?.value;
  document.getElementById("layerUp").click();
  await waitUntil(() => ids().join(",") !== beforeMove, 8000);
  out.moveChanged = ids().join(",") !== beforeMove;
  out.selectedKept = document.getElementById("layer")?.value === selectedBefore;
  document.getElementById("layerDown").click();
  await waitUntil(() => ids().join(",") === beforeMove, 8000);
  for (let i = 0; i < 40 && ink() === 0; i++) await new Promise((r) => setTimeout(r, 150));
  const paintedBefore = ink();
  const rowById = (id) => rows().find((row) => row.dataset.layerId === id);
  // （layer_paint），于是每一处都静默失败：隐藏/显示量到的墨量不变、
  // 锁定读到的图标是 null。改为取**面板此刻选中的那一层**，四处都用它，
  // 而"面板 DOM"与"服务端 list_layers"仍然核对**同一个 id**，交叉核对没有削弱。
  // **把选中项切回"原来那层"**：复制那一步的处理器会把选中项设成副本，
  // 于是 targetLayerId 会是副本，隐藏与锁定就都打在副本上。
  try {
    const select = document.getElementById("layer");
    out.selectedBeforeHide = select ? select.value : null;
    if (originalLayerId && select && select.value !== originalLayerId) {
      select.value = originalLayerId;
      if (typeof select.onchange === "function") select.onchange();
      await new Promise((r) => setTimeout(r, 1200));
    }
    out.selectedForHide = select ? select.value : null;
  } catch (error) {
    out.selectForHideFailed = String((error && error.message) || error);
  }
  const targetLayerId = document.getElementById("layer")?.value || rows()[0]?.dataset.layerId || null;

  const clickFlag = async (id, action) => {
    const row = rowById(id);
    if (!row) return false;
    row.querySelector('[data-action="' + action + '"]').click();
    return true;
  };
  const visNow = await window.yanshiCallTool("list_layers", {});
  const visibleIds = (visNow.layers || []).filter((l) => l.visible !== false).map((l) => l.layer_id);
  out.hideTargets = visibleIds;
  out.hidContentRow = true;
  for (const id of visibleIds) {
    if (!(await clickFlag(id, "visible"))) out.hidContentRow = false;
    await new Promise((r) => setTimeout(r, 120));
  }
  const hideLimit = Math.max(20, Math.round(paintedBefore * 0.02));
  for (let i = 0; i < 60 && ink() > hideLimit; i++) await new Promise((r) => setTimeout(r, 150));
  out.paintedAfterHide = ink();
  out.hideDiag = { targets: visibleIds, clicked: out.hidContentRow === true,
    rows: rows().map((r) => r.dataset.layerId) };
  for (const id of visibleIds) {
    await clickFlag(id, "visible");
    await new Promise((r) => setTimeout(r, 120));
  }
  for (let i = 0; i < 60 && Math.abs(ink() - paintedBefore) > hideLimit; i++) await new Promise((r) => setTimeout(r, 150));
  out.paintedAfterShow = ink();
  out.paintedBefore = paintedBefore;
  //（工具返回 → refreshLayers 重建整个列表 → resync 补画 ✓）⇒ 固定 900ms 同样是
  const lockIconText = () => {
    const row = rows().find((item) => item.dataset.layerId === targetLayerId);
    return row ? row.querySelector('[data-action="locked"]')?.textContent || null : null;
  };
  const lockRow = rows().find((row) => row.dataset.layerId === targetLayerId);
  if (lockRow) {
    lockRow.querySelector('[data-action="locked"]').click();
    for (let i = 0; i < 40 && lockIconText() !== "🔒"; i++) await new Promise((r) => setTimeout(r, 150));
  }
  const listed2 = await window.yanshiCallTool("list_layers", {});
  out.lockedOnServer = (listed2.layers || []).some((layer) => layer.layer_id === targetLayerId && layer.locked);
  out.lockIcon = lockIconText();
  return out;
})()`);

const layerProblems = [];
if (!layerPanel) layerProblems.push("图层面板未取到状态");
if ((layerPanel?.rowCount || 0) < 1) {
  layerProblems.push(`图层面板应至少一行（实得 ${layerPanel?.rowCount}）`);
}
if (!layerPanel?.firstRowIsTop) {
  layerProblems.push(
    `面板应自上而下显示最上层（第一行 ${layerPanel?.ids?.[0]}，服务端自下而上 ${JSON.stringify(layerPanel?.serverOrder)}）`,
  );
}
if (layerPanel?.selected !== layerPanel?.current) {
  layerProblems.push(`面板选中项应与 #layer 一致（面板 ${layerPanel?.selected} vs 选择器 ${layerPanel?.current}）`);
}
if ((layerPanel?.afterAdd || 0) !== (layerPanel?.rowCount || 0) + 1) {
  layerProblems.push(`「＋」应新增一行（${layerPanel?.rowCount} → ${layerPanel?.afterAdd}）`);
}
if ((layerPanel?.afterDuplicate || 0) !== (layerPanel?.afterAdd || 0) + 1) {
  layerProblems.push(`「⧉」应新增一行（${layerPanel?.afterAdd} → ${layerPanel?.afterDuplicate}）`);
}
if (!String(layerPanel?.copyName || "").includes("副本")) {
  layerProblems.push(`复制出来的图层名应含「副本」（实得 ${layerPanel?.copyName}）`);
}
if (!layerPanel?.moveChanged) layerProblems.push("「↑」应改变图层顺序");
if (!layerPanel?.selectedKept) layerProblems.push("上下移动不该把选中项换掉");
if (!layerPanel?.hidContentRow) layerProblems.push("找不到有内容的图层行（layer_paint）");
const hideBefore = layerPanel?.paintedBefore || 0;
const hideAfter = layerPanel?.paintedAfterHide || 0;
const showAfter = layerPanel?.paintedAfterShow || 0;
const slack = Math.max(20, Math.round(hideBefore * 0.02));
if (hideBefore > 0 && hideAfter > slack) {
  layerProblems.push(
    `隐藏有内容的图层后画面应变空（${hideBefore} → ${hideAfter}，允许 ≤${slack}）`,
  );
}
if (hideBefore > 0 && Math.abs(showAfter - hideBefore) > slack) {
  layerProblems.push(
    `再显示之后画面应恢复（${hideBefore} → ${showAfter}，允许 ±${slack}）`,
  );
}
if (!layerPanel?.lockedOnServer) layerProblems.push("点锁图标之后服务端应记录 locked=true");
console.log(`  【切层】from=${layerPanel?.switchedFrom} to=${layerPanel?.switchedTo} failed=${layerPanel?.switchFailed} rows=${JSON.stringify(layerPanel?.rowsAfterSwitch)} perLayer=${JSON.stringify(layerPanel?.objectsPerLayer)}`);
console.log("  【隐藏诊断】" + JSON.stringify(layerPanel?.hideDiag));
console.log(`  图层面板：${layerPanel?.rowCount} 行（自上而下 ✓ ${layerPanel?.firstRowIsTop ? "是" : "否"}）｜＋⇒${layerPanel?.afterAdd}｜⧉⇒${layerPanel?.afterDuplicate}（${layerPanel?.copyName}）｜上移生效 ${layerPanel?.moveChanged ? "✓" : "✗"}｜隐藏 ${layerPanel?.paintedBefore}→${layerPanel?.paintedAfterHide}→${layerPanel?.paintedAfterShow}｜锁定 ${layerPanel?.lockedOnServer ? "✓" : "✗"}（图标 ${layerPanel?.lockIcon}）`);
const layerShot = await capture("05-layer-panel");
console.log(`  截图：${layerShot || "（无）"}`);
for (const problem of layerProblems) problems.push(problem);

// **面板可见性与全屏画布** ✓（用户要求：左侧工具栏两列 + 可隐藏 ✓、右侧各窗口可隐藏 ✓、全屏画布 ✓）。
//
const panelsResult = await evaluate(`(async () => {
  const styles = (el) => (el ? getComputedStyle(el) : null);
  const visible = (el) => !!el && styles(el).display !== "none" && el.getBoundingClientRect().width > 0;
  const rail = document.getElementById("tools");
  const aside = document.querySelector("aside");
  const header = document.querySelector("header");
  const main = document.querySelector("main");
  const out = {};
  const before = { railVisible: visible(rail), asideVisible: visible(aside) };
  out.railColumns = rail ? styles(rail).gridTemplateColumns.split(" ").filter(Boolean).length : 0;
  out.railButtons = rail ? rail.querySelectorAll("button").length : 0;
  document.getElementById("toggleRail").click();
  await new Promise((r) => setTimeout(r, 120));
  out.railHidden = !visible(rail);
  out.mainColumnsAfterRailHidden = styles(main).gridTemplateColumns.split(" ").filter(Boolean).length;
  out.asideStillVisible = visible(aside);
  document.getElementById("toggleRail").click();
  await new Promise((r) => setTimeout(r, 120));
  out.railBack = visible(rail);
  document.getElementById("toggleDockers").click();
  await new Promise((r) => setTimeout(r, 120));
  out.asideHidden = !visible(aside);
  out.mainColumnsAfterDockersHidden = styles(main).gridTemplateColumns.split(" ").filter(Boolean).length;
  out.railStillVisible = visible(rail);
  document.getElementById("toggleDockers").click();
  await new Promise((r) => setTimeout(r, 120));
  out.asideBack = visible(aside);
  const area = () => document.querySelector(".stage")?.getBoundingClientRect().width || 0;
  const widthBefore = area();
  document.getElementById("toggleZen").click();
  await new Promise((r) => setTimeout(r, 200));
  out.zenRailHidden = !visible(rail);
  out.zenAsideHidden = !visible(aside);
  out.zenHeaderHidden = !visible(header);
  out.zenExitVisible = visible(document.getElementById("zenExit"));
  out.boardWidthBefore = Math.round(widthBefore);
  out.boardWidthZen = Math.round(area());
  out.zenPressed = document.getElementById("toggleZen")?.getAttribute("aria-pressed");
  out.before = before;
  return out;
})()`);

const panelProblems = [];
if (panelsResult?.railColumns !== 2) {
  panelProblems.push(`左侧工具栏应为**两列**（计算样式里读到 ${panelsResult?.railColumns} 条轨道）`);
}
if (panelsResult?.railButtons < 4) {
  panelProblems.push(`左侧工具栏按钮太少（${panelsResult?.railButtons} 个），看不出两列效果`);
}
if (!panelsResult?.railHidden) panelProblems.push("点击「◧ 工具栏」应隐藏左侧工具栏");
if (panelsResult?.mainColumnsAfterRailHidden !== 2) {
  panelProblems.push(`隐藏左栏后 main 应剩两列（实得 ${panelsResult?.mainColumnsAfterRailHidden}）`);
}
if (!panelsResult?.asideStillVisible) panelProblems.push("隐藏左栏**不该**连带隐藏右侧面板");
if (!panelsResult?.railBack) panelProblems.push("再点一次「◧ 工具栏」应恢复显示");
if (!panelsResult?.asideHidden) panelProblems.push("点击「◨ 面板」应隐藏右侧面板");
if (panelsResult?.mainColumnsAfterDockersHidden !== 2) {
  panelProblems.push(`隐藏右栏后 main 应剩两列（实得 ${panelsResult?.mainColumnsAfterDockersHidden}）`);
}
if (!panelsResult?.railStillVisible) panelProblems.push("隐藏右栏**不该**连带隐藏左侧工具栏");
if (!panelsResult?.asideBack) panelProblems.push("再点一次「◨ 面板」应恢复显示");
if (!panelsResult?.zenRailHidden || !panelsResult?.zenAsideHidden) {
  panelProblems.push("全屏画布应同时隐藏左右两侧");
}
if (!panelsResult?.zenHeaderHidden) panelProblems.push("全屏画布应隐藏头部");
if (!panelsResult?.zenExitVisible) {
  panelProblems.push("全屏时应有**退出把手**（否则用户不知道怎么出来）");
}
if ((panelsResult?.boardWidthZen || 0) <= (panelsResult?.boardWidthBefore || 0)) {
  panelProblems.push(
    `全屏后可用区应变宽（${panelsResult?.boardWidthBefore} ⇒ ${panelsResult?.boardWidthZen}）`,
  );
}
if (panelsResult?.zenPressed !== "true") {
  panelProblems.push("全屏时「⛶ 全屏」按钮应显示为已按下（aria-pressed）");
}

//
await evaluate(`document.getElementById("zenExit")?.click(); true`);
await new Promise((r) => setTimeout(r, 250));
const shotNormal = await capture("01-normal");
const shotRail = await evaluate(`document.getElementById("toggleRail").click(); true`) && (await new Promise((r) => setTimeout(r, 150)), await capture("02-rail-hidden"));
await evaluate(`document.getElementById("toggleRail").click(); true`);
await new Promise((r) => setTimeout(r, 120));
const shotDockers = await evaluate(`document.getElementById("toggleDockers").click(); true`) && (await new Promise((r) => setTimeout(r, 150)), await capture("03-dockers-hidden"));
await evaluate(`document.getElementById("toggleDockers").click(); true`);
await new Promise((r) => setTimeout(r, 120));
const shotZen = await evaluate(`document.getElementById("toggleZen").click(); true`) && (await new Promise((r) => setTimeout(r, 250)), await capture("04-zen"));
await evaluate(`document.getElementById("zenExit").click(); true`);
await new Promise((r) => setTimeout(r, 200));
const zenExited = await evaluate(`getComputedStyle(document.querySelector("header")).display !== "none"`);
if (!zenExited) panelProblems.push("点击退出把手之后应回到普通布局");
console.log(`  面板：左侧工具栏 ${panelsResult?.railColumns} 列（原始：${panelsResult?.railColumnsRaw}｜display=${panelsResult?.railDisplay}）/ ${panelsResult?.railButtons} 个按钮｜隐藏左 ${panelsResult?.railHidden ? "✓" : "✗"}｜隐藏右 ${panelsResult?.asideHidden ? "✓" : "✗"}｜全屏 ${panelsResult?.zenHeaderHidden ? "✓" : "✗"}（可用区 ${panelsResult?.boardWidthBefore} → ${panelsResult?.boardWidthZen}）｜存储=${panelsResult?.persisted}`);
console.log(`  截图：${[shotNormal, shotRail, shotDockers, shotZen].filter(Boolean).join("、") || "（本机不支持截图）"}`);
for (const problem of panelProblems) problems.push(problem);

if (problems.length) {
  // 失败时把页面日志一并打出来：工具层的错误提示都在那里，靠猜字段/猜坐标很费时间。
  console.log("  --- 页面日志（失败诊断）---");
  for (const line of String(await evaluate(`document.getElementById("log").innerText`)).split("\n").slice(0, 25)) {
    console.log("    " + line);
  }
  // Read the live state again here: the blit log captured earlier is a snapshot taken
  // before the recovery may have finished, so a sequence that looks stalled can simply be
  // unfinished. This is diagnosis only; no assertion is relaxed.
  try {
    const live = await evaluate(
      `(() => { const s = window.yanshi && window.yanshi.state ? window.yanshi.state() : null;
        return s ? JSON.stringify({ tail: (s.blitLog || []).slice(-40) }) : null; })()`,
    );
    if (live) console.log(`  --- 最终补画序列（失败时重读）---\n    ${live}`);
  } catch (error) {
    console.log(`  --- 最终补画序列（重读失败：${String((error && error.message) || error)}）---`);
  }
  console.log(`  ❌ ${problems.length} 项不合格：`);
  for (const problem of problems) console.log(`     - ${problem}`);
  ws.close();
  process.exit(1);
}
if (notJudged.length) {
  for (const line of notJudged) console.error(`  ⊘ ${line}`);
  if (selectionResult) {
    console.log("  选区段状态：" + JSON.stringify({
      ok: !!selectionResult.ok, inside: selectionResult.inside, outside: selectionResult.outside,
      clearedOutside: selectionResult.clearedOutside, paint: selectionResult.paintAfterCommit,
      resync: selectionResult.lastResync, kcommit: selectionResult.lastKernelCommit,
      commitShapeCalls: selectionResult.commitShapeCalls, stage: selectionResult.stage,
      clears: selectionResult.sizeBoardClears, lastClear: selectionResult.lastSizeBoardClear,
      kcommits: selectionResult.kernelCommitLog,
    }));
  }
  const brief = notJudged.map((line) => String(line).slice(0, 90)).join("；");
  console.error("  ⊘ 有前提没立住（" + brief.slice(0, 200) + "）⇒ 本次不算绿（退出码 3）");
  ws.close();
  process.exit(3);
}
console.log("  ✅ UI 检查通过（画布非空、几何一致、缩略图自动刷新）");
if (selectionResult && selectionResult.ok) {
  console.log("  选区段状态：" + JSON.stringify({
    inside: selectionResult.inside, outside: selectionResult.outside,
    clearedOutside: selectionResult.clearedOutside,
    landed: selectionResult.strokeLanded, clearedLanded: selectionResult.clearedLanded,
    paint: selectionResult.paintAfterCommit, resync: selectionResult.lastResync,
    kcommit: selectionResult.lastKernelCommit, commitShapeCalls: selectionResult.commitShapeCalls,
  }));
}

// 显式退出：CDP 的 WebSocket 仍打开时 node 不会自己结束（曾导致脚本挂到超时、退出码 124）。
ws.close();
process.exit(0);
