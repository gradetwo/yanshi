#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）
import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（浏览器/CDP 可能没起来）⇒ 退出码 3");
  process.exit(3);
}, Number(process.env.YANSHI_JUDGE_TIMEOUT_MS || 300000));
__judgeTimeout.unref();

// **「默认导出 = 整幅文档」判据** —— 外部审计的 P0 交付正确性缺陷：
// 不是文档。真因在 `viewer-app.js` 的点击处理器：本地优先那条直接
// `board.toBlob(...)`，而 `board.width/height` 是**视口的文档像素数**（见 `sizeBoards` 的注释）。
//
//   ① **默认导出**（`#exportPng`）在显示缩放 ≠ 适配时必须落下一个 **文档尺寸** 的 PNG。
//   ② **显式"导出当前视图"**（`#exportPngView`）必须存在、且落下的 PNG 恰好是
//      当时视口的文档像素尺寸 —— 证明"导出视口"这条路**被保留下来了**、
//      但它是**显式的、被标明的**，而不是默认偷偷裁一刀。
//
// 用法（经 `scripts/run-criteria.sh` 时它传 `<viewer-url> <base> <token> <cdp-port>`）：
//   node scripts/browser-export-full-document.mjs "<viewer-url>" [base] [token] [cdpPort]
// 直接跑（`scripts/with-temp-server.sh node scripts/browser-export-full-document.mjs`）时
// 只有 `<viewer-url>`：base/token 从它推导、CDP 端口从 `CDP_PORT`（缺省 9333）取。
//
const url = process.argv[2];
if (!url) {
  console.error("用法: node scripts/browser-export-full-document.mjs <viewer-url> [base] [token] [cdpPort]");
  process.exit(2);
}
const fs = await import("node:fs");
const parsed = new URL(url);
const base = (process.argv[3] && process.argv[3].startsWith("http") ? process.argv[3] : parsed.origin).replace(/\/$/, "");
const port = process.env.CDP_PORT || process.argv[5] || "9333";
const dir = process.env.EXPORT_DL_DIR || "/var/tmp/yanshi-export-full-document";
const DOC = "crit_export_full";
const W = Number(process.env.EXPORT_DOC_SIZE) || 1024;
const H = W;

const failures = [];
const notes = [];

function pngSize(bytes) {
  if (bytes.length < 24) return null;
  if (bytes.readUInt32BE(0) !== 0x89504e47) return null;
  return { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
}

/// **把 8 位 RGB/RGBA PNG 真的解开** ✓ —— 判据不能只看 IHDR 的宽高 ✓：
/// 一个"尺寸对、内容空"的整幅导出会骗过尺寸断言 ✗（内核折叠不了的重内容正是这种）。
/// 编码器有两种：本地内核是 `encode_png`（filter 0 ✓）、浏览器 `toBlob` 可能用 1–4 ✓
/// ⇒ 这里把五种 filter 都实现 ✓（只支持 8 位、非隔行；这两种之外返回 null ⇒ 判据明说不会去猜 ✗）。
async function pngDecode(bytes) {
  const zlib = await import("node:zlib");
  if (bytes.length < 8 || bytes.readUInt32BE(0) !== 0x89504e47) return null;
  let off = 8;
  let width = 0, height = 0, bitDepth = 0, colorType = 0, interlace = 0;
  const idat = [];
  while (off + 8 <= bytes.length) {
    const len = bytes.readUInt32BE(off);
    const type = bytes.toString("ascii", off + 4, off + 8);
    const data = bytes.subarray(off + 8, off + 8 + len);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
      interlace = data[12];
    } else if (type === "IDAT") idat.push(data);
    else if (type === "IEND") break;
    off += 12 + len;
  }
  if (bitDepth !== 8 || interlace !== 0 || (colorType !== 6 && colorType !== 2)) return null;
  const channels = colorType === 6 ? 4 : 3;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const out = Buffer.alloc(height * stride);
  const paeth = (a, b, c) => {
    const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
    return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
  };
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const src = raw.subarray(y * (stride + 1) + 1, y * (stride + 1) + 1 + stride);
    const dst = out.subarray(y * stride, (y + 1) * stride);
    const up = y > 0 ? out.subarray((y - 1) * stride, y * stride) : null;
    for (let i = 0; i < stride; i++) {
      const a = i >= channels ? dst[i - channels] : 0;
      const b = up ? up[i] : 0;
      const c = up && i >= channels ? up[i - channels] : 0;
      let value = src[i];
      if (filter === 1) value += a;
      else if (filter === 2) value += b;
      else if (filter === 3) value += (a + b) >> 1;
      else if (filter === 4) value += paeth(a, b, c);
      dst[i] = value & 0xff;
    }
  }
  return { width, height, channels, pixels: out };
}
/// **墨量** ✓：文档背景是白的 ✓、画的那笔是深灰（10,10,10）✓ ⇒ 数"明显不是背景"的像素 ✓。
function inkCount(image) {
  if (!image) return null;
  let ink = 0;
  const { pixels, channels } = image;
  for (let i = 0; i + channels - 1 < pixels.length; i += channels) {
    if (pixels[i] < 200 || pixels[i + 1] < 200 || pixels[i + 2] < 200) ink++;
  }
  return ink;
}

async function waitForFile(listDir, timeoutMs) {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    const files = fs.existsSync(listDir) ? fs.readdirSync(listDir).filter((n) => !n.endsWith(".crdownload")) : [];
    if (files.length > 0) return files;
    await sleep(200);
  }
  return fs.existsSync(listDir) ? fs.readdirSync(listDir).filter((n) => !n.endsWith(".crdownload")) : [];
}

// ① 造一份 1024×1024 的文档并画一笔（空文档导出来全是背景，分不清"整幅"与"空白视口"）。
let created;
try {
  created = await fetch(`${base}/api/documents`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: DOC, width: W, height: H }),
  }).then((r) => r.json());
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上服务端：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
if (!created || !created.token) {
  console.error("❌ 无法创建 " + W + "×" + H + " 文档（服务端没给 token）⇒ 判据前置不成立：" + JSON.stringify(created));
  process.exit(1);
}
const token = created.token;
const post = async (tool, args) => {
  try {
    return (await fetch(`${base}/api/tools?doc=${DOC}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ tool, arguments: args }),
    })).json();
  } catch (error) {
    console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上服务端：" + error.message + " ⇒ 退出码 3");
    process.exit(3);
  }
};
const layer = await post("create_layer", { layer_id: "layer_default", name: "l" });
const layers = await post("list_layers", {});
const layerId = (layer && layer.ok && layer.layer_id) ||
  ((layers && layers.layers) || []).map((l) => l.layer_id || l.id).filter(Boolean)[0];
if (!layerId) {
  console.error("❌ 文档里没有可用图层 ⇒ 判据前置不成立：" + JSON.stringify({ layer, layers }).slice(0, 300));
  process.exit(1);
}
const stroke = await post("brush_stroke", {
  layer_id: layerId,
  brush: "classic-brush",
  size: 32,
  color: { r: 10, g: 10, b: 10, a: 255 },
  points: [[80, 120, 0.9], [300, 120, 0.9], [520, 300, 0.9], [900, 900, 0.9]],
});
notes.push("造文档：" + W + "×" + H + "｜layer=" + layerId + "｜create_layer.ok=" + (layer && layer.ok) + "｜brush_stroke.ok=" + (stroke && stroke.ok));
if (!stroke || stroke.ok === false) {
  console.error("❌ 造文档失败（画不出笔迹）⇒ 判据前置不成立：" + JSON.stringify(stroke).slice(0, 300));
  process.exit(1);
}

// ② 连 CDP（页面由 runner 打开；这里自己导航到 1024×1024 那份文档）。
let targets;
try {
  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
} catch (error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");
  process.exit(3);
}
const page = targets.find((t) => t.type === "page" && t.url.startsWith(parsed.origin)) || targets.find((t) => t.type === "page");
if (!page) {
  console.error("❌ 没有页面调试目标（Chromium 是否以 --remote-debugging-port=" + port + " 启动？）⇒ 判据自身前提不成立（不是产品问题）");
  process.exit(3);
}
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();
const consoleLines = [];
let fetchCutHandler = null;
socket.onmessage = (event) => {
  const m = JSON.parse(event.data);
  if (fetchCutHandler && m.method === "Fetch.requestPaused") { void fetchCutHandler(m); return; }
  if (m.method === "Runtime.consoleAPICalled") consoleLines.push((m.params.args || []).map((a) => String(a.value ?? a.description ?? "")).join(" "));
  if (m.method === "Runtime.exceptionThrown") consoleLines.push("exception: " + (m.params.exceptionDetails?.exception?.description || m.params.exceptionDetails?.text || ""));
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
};
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) =>
  new Promise((resolve) => { const id = nextId++; pending.set(id, resolve); socket.send(JSON.stringify({ id, method, params: params || {} })); });
const evaluate = async (expr) =>
  (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result?.result?.value;
const KERNEL_WAIT_MS = Number(process.env.YANSHI_KERNEL_WAIT_MS || 120000);
const waitFor = async (expr, label, timeoutMs = KERNEL_WAIT_MS) => {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    if (await evaluate(expr)) return true;
    await sleep(250);
  }
  console.error("  ⏱ 等待超时：" + label);
  return false;
};

await send("Runtime.enable");
await send("Page.enable");
await send("Emulation.setDeviceMetricsOverride", {
  width: 1280,
  height: 900,
  deviceScaleFactor: 1,
  mobile: false,
});
await send("Page.setDownloadBehavior", { behavior: "allow", downloadPath: dir }).catch(() => undefined);
await send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: dir, eventsEnabled: true }).catch(() => undefined);
fs.rmSync(dir, { recursive: true, force: true });
fs.mkdirSync(dir, { recursive: true });

//     `browser-dodge-burn`（`gotoLang`）的先例钉死中文；英文那面的回执由 `browser-i18n`
const viewerUrl = `${base}/?doc=${DOC}&token=${token}&lang=zh`;
await send("Page.navigate", { url: viewerUrl });
if (!(await waitFor(`document.readyState === "complete" && !!document.getElementById("exportPng") && !!window.yanshi`, "查看器就绪", 40000))) {
  console.error("❌ 查看器没就绪 ⇒ 判据无效");
  process.exit(3);
}
// 内核就绪 = 本地导出那条路可用（离线优先的出口）。等不到也继续：在线还有服务端那条。
await waitFor(`window.yanshiStats.wasm === true`, "WASM 内核就绪", KERNEL_WAIT_MS);
await waitFor(
  `(() => { const s = window.yanshi.state && window.yanshi.state(); return !!(s && s.docSize && s.docSize.w > 0); })()`,
  "文档尺寸就绪", 30000
);

const zoomProbe = async (label) => {
  const snap = await evaluate(`(() => {
    const s = (window.yanshi && window.yanshi.state) ? window.yanshi.state() : null;
    const box = document.getElementById("zoomInput");
    const label0 = document.getElementById("zoom");
    return {
      docSize: s && s.docSize ? (s.docSize.w + "x" + s.docSize.h) : null,
      zoomState: s ? s.zoom : null,
      inputValue: box ? box.value : null,
      label: label0 ? String(label0.textContent) : null,
    };
  })()`);
  console.log(`  ⓘ ${label}：docSize=${zoomProbe0(snap)}｜state.zoom=${snap?.zoomState}｜` +
    `#zoomInput=${JSON.stringify(snap?.inputValue)}｜#zoom=${JSON.stringify(snap?.label)}`);
  return snap;
};
const zoomProbe0 = (s) => JSON.stringify(s?.docSize ?? null);
await zoomProbe("设值前");
const zoomSet = await evaluate(`(() => {
  const box = document.getElementById("zoomInput");
  if (!box) return "no-input";
  box.value = "200";
  box.dispatchEvent(new Event("change", { bubbles: true }));
  return "set";
})()`);
//
//     `  设值前：docSize="1024x1024"｜state.zoom=0.3876953125｜#zoomInput="100"｜#zoom="100%"`
let zoomTook = false;
for (let i = 0; i < 20; i += 1) {
  await sleep(200);
  const shown = await evaluate(`(() => {
    const s = (window.yanshi && window.yanshi.state) ? window.yanshi.state() : null;
    return s && typeof s.zoom === "number" ? s.zoom : NaN;
  })()`);
  if (Number.isFinite(shown) && shown > 1.5) { zoomTook = true; break; }
}
if (!zoomTook) {
  await zoomProbe("设值后（失败时）");
  console.error("❌ 设了 200% 但页面显示的缩放仍在适配档 ⇒ 设置那一步没生效（判据前置不成立）");
  process.exit(1);
}
await zoomProbe("设值后（成功时）");
await sleep(300);
//   ③ 兜底：`state().zoom`（用户缩放）> 1.05。
const view = await evaluate(`(() => {
  const s = window.yanshi.state();
  const label = document.getElementById("zoom");
  const percent = label ? parseInt(String(label.textContent).replace("%", ""), 10) : NaN;
  const inputVal = document.getElementById("zoomInput") ? document.getElementById("zoomInput").value : null;
  return { docSize: s.docSize, viewport: s.viewport, userZoom: s.userZoom,
           zoomPercent: percent, zoomInputValue: inputVal };
})()`);
const vp = view && view.viewport;
const vpArea = vp ? vp.w * vp.h : 0;
const docArea = (view && view.docSize) ? view.docSize.w * view.docSize.h : 0;
const viewportSmaller = docArea > 0 && vpArea > 0 && vpArea < docArea * 0.8;
const percentBig = Number.isFinite(view.zoomPercent) && view.zoomPercent > 105;
const userZoomBig = view && typeof view.userZoom === "number" && view.userZoom > 1.05;
const leftFit = percentBig || viewportSmaller || userZoomBig;
notes.push("显示缩放：" + zoomSet + "｜" + JSON.stringify(view));
if (zoomSet !== "set" || !view || !view.docSize || view.docSize.w !== W || view.docSize.h !== H) {
  console.error("❌ 没拿到 1024×1024 的文档尺寸（拿到 " + JSON.stringify(view) + "）⇒ 判据前置不成立");
  process.exit(1);
}
if (!leftFit) {
  console.error("❌ 显示缩放没有离开适配档（三条证据都不成立：zoomPercent=" + view.zoomPercent +
    " vpArea=" + vpArea + " docArea=" + docArea + " userZoom=" + view.userZoom + "）⇒ 判据失去区分力");
  process.exit(1);
}
const viewportW = Math.round(view.viewport.w);
const viewportH = Math.round(view.viewport.h);
notes.push("此刻视口的文档像素：" + viewportW + "×" + viewportH +
  "（文档 " + W + "×" + H + " ⇒ 若导出等于它，就是「视口裁剪」✗）");
if (viewportW === W && viewportH === H) {
  console.error("❌ 视口恰好等于文档 ⇒ 本判据无法区分（窗口太大或缩放没生效）✗");
  process.exit(1);
}

fs.rmSync(dir, { recursive: true, force: true });
fs.mkdirSync(dir, { recursive: true });
const clickedFull = await evaluate(`(() => { const b = document.getElementById("exportPng"); if (!b) return "no-button"; b.click(); return "clicked"; })()`);
const fullFiles = await waitForFile(dir, 12000);
let fullSize = null;
let fullInk = null;
if (fullFiles.length > 0) {
  const bytes = fs.readFileSync(`${dir}/${fullFiles[0]}`);
  fullSize = pngSize(bytes);
  fullInk = inkCount(await pngDecode(bytes));
  notes.push("默认导出：文件 " + fullFiles[0] + "｜" + bytes.length + " 字节｜像素 " +
    (fullSize ? fullSize.width + "×" + fullSize.height : "（不是 PNG）") + "｜墨量 " + fullInk);
} else {
  notes.push("默认导出：**下载目录里没有任何文件**");
}
// 是 **prepend 兄弟 div**，条目里**没有 `\n`** ⇒ 旧写法 `textContent.split("\n")` 拿到的是
const lastLogLine = async (needle) => await evaluate(
  `(() => { const d = [...document.querySelectorAll("#log div")].find((x) => (x.textContent || "").includes(${JSON.stringify(needle)})); return d ? d.textContent.trim().slice(0, 240) : ""; })()`);
const fullLog = await lastLogLine("已导出 PNG");
notes.push("默认导出日志：" + JSON.stringify(fullLog));
const fullStats = await evaluate(`window.yanshiStats.lastExport || null`);
notes.push("默认导出 lastExport：" + JSON.stringify(fullStats));
if (clickedFull !== "clicked") failures.push("找不到默认导出按钮 #exportPng ⇒ 判据无效 ✗");
if (fullFiles.length === 0) failures.push("默认导出没有落下任何文件 ✗");
else if (!fullSize) failures.push("默认导出的文件不是 PNG（读不出 IHDR）✗");
else if (fullSize.width !== W || fullSize.height !== H) {
  failures.push("默认导出的 PNG 是 " + fullSize.width + "×" + fullSize.height +
    "，而文档是 " + W + "×" + H + "（视口是 " + viewportW + "×" + viewportH + "）⇒ **默认导出偷偷裁成了视口** ✗");
} else if (fullInk !== null && fullInk < 500) {
  failures.push("默认导出的整幅 PNG 尺寸对了，但**几乎没有笔迹**（墨量 " + fullInk +
    "）⇒ 导出的是一张空文档 ✗");
}

const viewButtonExists = await evaluate(`!!document.getElementById("exportPngView")`);
let viewSize = null;
let viewLog = "";
if (viewButtonExists) {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  const viewportNow = await evaluate(`(() => { const v = window.yanshi.state().viewport; return { w: Math.round(v.w), h: Math.round(v.h) }; })()`);
  const clickedView = await evaluate(`(() => { const b = document.getElementById("exportPngView"); if (!b) return "no-button"; b.click(); return "clicked"; })()`);
  const viewFiles = await waitForFile(dir, 12000);
  if (viewFiles.length > 0) {
    const bytes = fs.readFileSync(`${dir}/${viewFiles[0]}`);
    viewSize = pngSize(bytes);
    notes.push("显式视口导出：" + viewFiles[0] + "｜像素 " + (viewSize ? viewSize.width + "×" + viewSize.height : "（不是 PNG）") +
      "｜当时视口 " + viewportNow.w + "×" + viewportNow.h);
  } else {
    notes.push("显式视口导出：**没有文件**");
  }
  viewLog = await evaluate(`(() => { const d = [...document.querySelectorAll("#log div")].find((x) => { const t = x.textContent || ""; return t.includes("当前视图") || t.includes("视口"); }); return d ? d.textContent.trim().slice(0, 240) : ""; })()`);
  notes.push("显式视口导出日志：" + JSON.stringify(viewLog));
  if (clickedView !== "clicked") failures.push("视口导出按钮点不到 ✗");
  else if (viewFiles.length === 0) failures.push("显式「导出当前视图」没有落下任何文件 ✗");
  else if (!viewSize) failures.push("显式「导出当前视图」的文件不是 PNG ✗");
  else if (viewSize.width !== viewportNow.w || viewSize.height !== viewportNow.h) {
    failures.push("显式「导出当前视图」的 PNG 是 " + viewSize.width + "×" + viewSize.height +
      "，当时视口是 " + viewportNow.w + "×" + viewportNow.h + " ✗");
  } else if (!/当前视图|视口/.test(viewLog)) {
    failures.push("显式视口导出没有在日志里**明确标注**它是当前视图 ⇒ 用户分不清两条路 ✗");
  }
} else {
  failures.push("没有显式的「导出当前视图」入口 #exportPngView ⇒ 视口导出被删掉了，用户再也没法导当前视图 ✗");
}

//
//      `render_region` 是**只读工具** ✓ ⇒ `fetchOrLocal` 会把它的 JSON **按 URL+参数缓存** ✓
const DOC_OFF = DOC + "_off";
const createdOff = await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: DOC_OFF, width: W, height: H }),
}).then((r) => r.json());
if (!createdOff || !createdOff.token) {
  console.error("❌ 无法创建离线阶段的文档 ⇒ 判据前置不成立");
  process.exit(1);
}
const postOff = async (tool, args) =>
  (await fetch(`${base}/api/tools?doc=${DOC_OFF}&token=${createdOff.token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }),
  })).json();
const strokeOff = await postOff("brush_stroke", {
  layer_id: "layer_default", brush: "classic-brush", size: 32,
  color: { r: 10, g: 10, b: 10, a: 255 },
  points: [[80, 120, 0.9], [300, 120, 0.9], [520, 300, 0.9], [900, 900, 0.9]],
});
if (!strokeOff || strokeOff.ok === false) {
  console.error("❌ 离线阶段的文档画不出笔迹 ⇒ 判据前置不成立：" + JSON.stringify(strokeOff).slice(0, 200));
  process.exit(1);
}
// **★★★ 离线阶段重新导航也必须带 `render=client` ✗ ★★★**（**第 782 轮 ✓）
//   **∴ 同上 ✗**：** `base` **是**服务端 base**✗ ⇒ **∴ 只写 `base/?doc=…` **会丢掉** `render=client`** ✓
await send("Page.navigate", { url: `${base}/?doc=${DOC_OFF}&token=${createdOff.token}&lang=zh&render=client` });
if (!(await waitFor(`document.readyState === "complete" && !!document.getElementById("exportPng") && window.yanshiStats.docId === "${DOC_OFF}"`, "离线阶段文档就绪", 40000))) {
  console.error("❌ 离线阶段文档没就绪 ⇒ 判据无效");
  process.exit(3);
}
await waitFor(`window.yanshiStats.wasm === true`, "离线阶段内核就绪", KERNEL_WAIT_MS);
await send("Page.reload", { ignoreCache: false });
if (!(await waitFor(`document.readyState === "complete" && !!document.getElementById("exportPng") && window.yanshiStats.docId === "${DOC_OFF}"`, "离线阶段重载后就绪", 40000))) {
  console.error("❌ 离线阶段重载后没就绪 ⇒ 判据无效");
  process.exit(3);
}
const controlled = await evaluate(`!!navigator.serviceWorker.controller`);
// **断网前要让"在线那一趟"真的跑完** ✗ —— 画布的服务端补画（`render_region raw` + blob ✓）
const boardInked = await waitFor(`(() => {
  const b = document.getElementById("board");
  if (!b || !b.width) return false;
  const d = b.getContext("2d").getImageData(0, 0, b.width, b.height).data;
  let ink = 0;
  for (let i = 0; i + 3 < d.length; i += 4) if (d[i] < 200 || d[i + 1] < 200 || d[i + 2] < 200) ink++;
  window.__offlineBoardInk = ink;
  return ink > 500;
})()`, "离线前画布已有墨（在线补画完成）", 20000);
const boardInk = await evaluate(`window.__offlineBoardInk || 0`);
const viewOffline = await evaluate(`(() => { const s = window.yanshi.state(); return { viewport: s.viewport, needsServerPixels: s.needsServerPixels }; })()`);
notes.push("离线前：画布有墨=" + boardInked + "（墨量 " + boardInk + "）｜" + JSON.stringify(viewOffline));
const onlineConsoleCount = consoleLines.length;

const offlineDir = dir;
const swTarget = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json())
  .find((t) => t.type === "service_worker");
let swStubbed = false;
let swSocket = null;
if (swTarget) {
  swSocket = new WebSocket(swTarget.webSocketDebuggerUrl);
  let swId = 1;
  const swPending = new Map();
  swSocket.onmessage = (event) => {
    const m = JSON.parse(event.data);
    if (m.id && swPending.has(m.id)) { swPending.get(m.id)(m); swPending.delete(m.id); }
  };
  await new Promise((open) => { swSocket.onopen = open; });
  const swSend = (method, params) => new Promise((resolve) => {
    const id = swId++; swPending.set(id, resolve); swSocket.send(JSON.stringify({ id, method, params: params || {} }));
  });
  await swSend("Runtime.enable");
  const stubbed = (await swSend("Runtime.evaluate", {
    awaitPromise: true, expression: `(() => { if (!self.__yanshiRealFetch) self.__yanshiRealFetch = self.fetch;
      self.fetch = () => Promise.reject(new TypeError("yanshi-offline-stub")); return typeof self.fetch; })()`,
    returnByValue: true,
  })).result?.result?.value;
  swStubbed = stubbed === "function";
}
if (swSocket) swSocket.close();
notes.push("离线：页面由 SW 接管=" + controlled + "｜页面断网" +
  (swTarget ? (swStubbed ? " + SW 的 self.fetch 已打成必然失败 ✓" : "（SW 桩没装上 ✗）") : "（没有 SW 调试目标 ✗）"));
const restoreSwFetch = async () => {
  if (!swTarget) return;
  try {
    const back = new WebSocket(swTarget.webSocketDebuggerUrl);
    const backPending = new Map(); let backId = 1;
    back.onmessage = (event) => { const m = JSON.parse(event.data);
      if (m.id && backPending.has(m.id)) { backPending.get(m.id)(m); backPending.delete(m.id); } };
    await new Promise((open) => { back.onopen = open; });
    const backSend = (method, params) => new Promise((resolve) => {
      const id = backId++; backPending.set(id, resolve); back.send(JSON.stringify({ id, method, params: params || {} })); });
    await backSend("Runtime.enable");
    await backSend("Runtime.evaluate", {
      expression: `(() => {
        if (self.__yanshiRealFetch) { self.fetch = self.__yanshiRealFetch; delete self.__yanshiRealFetch; }
        return typeof self.fetch; })()`,
      returnByValue: true,
    });
    back.close();
  } catch (error) {
    console.error("⚠ 还原 SW 的 self.fetch 失败：" + (error && error.message || error));
  }
};
await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
const installFetchCut = async (target, sendOn) => {
  const handler = async (m) => {
    const url = m.params.request.url || "";
    if (url.includes("/api/")) {
      await sendOn("Fetch.failRequest", { requestId: m.params.requestId, errorReason: "InternetDisconnected" });
    } else {
      await sendOn("Fetch.continueRequest", { requestId: m.params.requestId });
    }
  };
  await sendOn("Fetch.enable", { patterns: [{ urlPattern: "*" }] });
  return handler;
};
fetchCutHandler = await installFetchCut(page, send);
let swCut = null;
if (swTarget) {
  swCut = new WebSocket(swTarget.webSocketDebuggerUrl);
  let swId = 1;
  const swPending = new Map();
  const swSend = (method, params) => new Promise((resolve) => {
    const id = swId++; swPending.set(id, resolve); swCut.send(JSON.stringify({ id, method, params: params || {} }));
  });
  const handler = async (m) => {
    const url = m.params.request.url || "";
    if (url.includes("/api/")) await swSend("Fetch.failRequest", { requestId: m.params.requestId, errorReason: "InternetDisconnected" });
    else await swSend("Fetch.continueRequest", { requestId: m.params.requestId });
  };
  swCut.onmessage = (event) => {
    const m = JSON.parse(event.data);
    if (m.method === "Fetch.requestPaused") { void handler(m); return; }
    if (m.id && swPending.has(m.id)) { swPending.get(m.id)(m); swPending.delete(m.id); }
  };
  await new Promise((open) => { swCut.onopen = open; });
  await swSend("Fetch.enable", { patterns: [{ urlPattern: "*" }] });
}
const offlineProbe = await evaluate(`(async () => {
  try {
    const response = await fetch("/api/tools/render_region?doc=" + window.yanshiStats.docId +
      "&token=" + window.yanshiStats.token, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ region: { x: 0, y: 0, w: ${W}, h: ${H} } }),
    });
    return "status=" + response.status;
  } catch (error) { return "threw:" + error.message; }
})()`);
notes.push("离线基线探针（裸 fetch 整幅 render_region）⇒ " + offlineProbe);
if (!/^threw:/.test(String(offlineProbe))) {
  console.error("❌ 断网没生效（裸 fetch 得到 " + offlineProbe + "）⇒ 这条离线结论不成立，判据自己作废");
  await restoreSwFetch();
  process.exit(1);
}
//（实测 cleared=blocked ✓）；直接把 `json` store 里含 `render_region` 的条目写成 `{}` 则**立刻生效** ✓。
const poisoned = await evaluate(`(async () => {
  try {
    const db = await new Promise((resolve, reject) => {
      const request = indexedDB.open("yanshi-local-v1");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    const keys = await new Promise((resolve, reject) => {
      const tx = db.transaction("json", "readonly");
      const request = tx.objectStore("json").getAllKeys();
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    const targets = keys.filter((k) => String(k).includes("render_region"));
    await new Promise((resolve, reject) => {
      const tx = db.transaction("json", "readwrite");
      const store = tx.objectStore("json");
      for (const key of targets) store.put({ key: key, text: "{}", at: Date.now() });
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
    });
    db.close();
    return "poisoned " + targets.length + "/" + keys.length;
  } catch (error) { return "threw:" + error.message; }
})()`);
notes.push("离线：毒化缓存的整幅渲染条目 ⇒ " + poisoned);
fs.rmSync(offlineDir, { recursive: true, force: true });
fs.mkdirSync(offlineDir, { recursive: true });
const clickedOffline = await evaluate(`(() => { const b = document.getElementById("exportPng"); if (!b) return "no-button"; b.click(); return "clicked"; })()`);
const offlineFiles = await waitForFile(offlineDir, 15000);
let offlineSize = null;
let offlineInk = null;
if (offlineFiles.length > 0) {
  const bytes = fs.readFileSync(`${offlineDir}/${offlineFiles[0]}`);
  offlineSize = pngSize(bytes);
  offlineInk = inkCount(await pngDecode(bytes));
  notes.push("离线默认导出：文件 " + offlineFiles[0] + "｜" + bytes.length + " 字节｜像素 " +
    (offlineSize ? offlineSize.width + "×" + offlineSize.height : "（不是 PNG）") + "｜墨量 " + offlineInk);
} else {
  notes.push("离线默认导出：**下载目录里没有任何文件**");
}
const offlineStats = await evaluate(`window.yanshiStats.lastExport || null`);
const offlineLog = await lastLogLine("已导出 PNG");
notes.push("离线 lastExport：" + JSON.stringify(offlineStats));
notes.push("离线默认导出日志：" + JSON.stringify(offlineLog));
if (clickedOffline !== "clicked") failures.push("离线时找不到默认导出按钮 ⇒ 判据无效 ✗");
if (offlineFiles.length === 0) failures.push("离线时默认导出**没有落下任何文件** ⇒ 离线导出能力被弄坏了 ✗");
else if (!offlineSize) failures.push("离线默认导出的文件不是 PNG ✗");
else if (offlineSize.width !== W || offlineSize.height !== H) {
  failures.push("离线默认导出的 PNG 是 " + offlineSize.width + "×" + offlineSize.height +
    "，而文档是 " + W + "×" + H + " ⇒ 离线又把默认变回「视口裁剪」✗");
} else if (!/整幅/.test(offlineLog)) {
  failures.push("离线默认导出的日志没有写明它是整幅 ⇒ 边界没说清（不许静默）✗");
} else if (/^poisoned/.test(String(poisoned)) && offlineStats && offlineStats.source !== "local-full") {
  failures.push("缓存已毒化、又断网，却没走本地整幅合成那条（source=" + offlineStats.source + "）⇒ 证据与实现不符 ✗");
}
await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
await send("Fetch.disable").catch(() => undefined);
fetchCutHandler = null;
if (swCut) swCut.close();
await restoreSwFetch();

const errors = consoleLines.slice(0, onlineConsoleCount).filter((l) =>
  /error|uncaught|exception|failed/i.test(l) && !/favicon/i.test(l) &&
  !/Failed to fetch|ERR_INTERNET|NetworkError|yanshi-offline-stub/i.test(l));
notes.forEach((n) => console.log("  · " + n));
if (errors.length) notes.push("控制台错误 " + errors.length + " 条");
console.log("  · 控制台错误：" + errors.length);
if (errors.length > 0) failures.push("控制台有错误：" + errors[0].slice(0, 160));
if (failures.length) {
  console.log("  ✗ " + failures.join("；"));
  socket.close();
  process.exit(1);
}
console.log("  ✓ 默认导出 = 整幅文档 " + W + "×" + H + "（缩放 ≠ 适配时也是；离线也是 " +
  (offlineSize ? offlineSize.width + "×" + offlineSize.height : "?") + "）；显式「导出当前视图」= " +
  (viewSize ? viewSize.width + "×" + viewSize.height : "?"));
socket.close();
process.exit(0);
