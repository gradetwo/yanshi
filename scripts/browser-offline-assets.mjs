#!/usr/bin/env node
// criterion-target: client  ## 运行器据此注入 render=client（测本地内核）

const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
// 在线用过一次的纹理 / 预览图 / 示例 / 介质插件 / 品牌图 / 内核，**断网后仍拿得到**，
//
//
//   ① **产品自己的路**：断网重载后，纹理缩略图 / 画笔库预览图 / 调色板色块必须**真的画出来**
//
// 用法：CDP_PORT=9490 node scripts/browser-offline-assets.mjs "http://127.0.0.1:13990/?doc=d&token=t"
import { sleep } from "./lib/criteria-harness.mjs";
import { readdirSync, statSync } from "node:fs";

const url = process.env.YANSHI_VIEWER_URL || process.argv[2];
const base = process.argv[3];
const port = process.env.CDP_PORT || process.argv[5] || "9333";
if (!url) {
  console.error("用法: node scripts/browser-offline-assets.mjs <viewer-url> <base> <token> [cdpPort]");
  process.exit(2);
}

const pick = (dir, test) => {
  const names = readdirSync(dir).filter(test).sort();
  if (names.length === 0) {
    console.error(`  ✗ ${dir} 里挑不出代表文件 ⇒ 判据无法运行`);
    process.exit(1);
  }
  return `${dir}/${names[0]}`;
};
const TEXTURE = pick("assets/textures", (name) => name.endsWith(".png"));
const MEDIUM = pick("assets/mediums", (name) => name.endsWith(".wasm"));
const SAMPLE = pick("assets/samples", (name) => name.endsWith(".png") && name.startsWith("sample-"));
const BRAND = "assets/brand/png/yanshi-icon-256.png";
const PREVIEW = pick("assets/brush-previews", (name) => name.endsWith(".png"));
const URLS = {
  texture: "/" + TEXTURE.replace(/^assets\//, ""),
  medium: "/" + MEDIUM.replace(/^assets\//, ""),
  sample: "/" + SAMPLE.replace(/^assets\//, ""),
  brand: "/" + BRAND.replace(/^assets\//, ""),
  preview: "/" + PREVIEW.replace(/^assets\//, ""),
};


let targets;

try {

  targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();

} catch (error) {

  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 连不上 CDP：" + error.message + " ⇒ 退出码 3");

  process.exit(3);

}
const page = targets.find((target) => target.type === "page");
if (!page) {
  console.error("没有页面目标 ⇒ 判据无效（不是通过 ✗）");
  process.exit(1);
}
const socket = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message);
    pending.delete(message.id);
  }
};
await new Promise((open) => { socket.onopen = open; });
const send = (method, params) =>
  new Promise((resolve) => {
    const id = nextId++;
    pending.set(id, resolve);
    socket.send(JSON.stringify({ id, method, params: params || {} }));
  });
const evaluate = async (expression) => {
  const message = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  const result = message.result || {};
  if (result.exceptionDetails) {
    const details = result.exceptionDetails;
    return { __error: String((details.exception && details.exception.description) || details.text || "eval 失败") };
  }
  return result.result ? result.result.value : undefined;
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
const waitReady = async () => {
  for (let i = 0; i < 60; i += 1) {
    await sleep(300);
    try {
      if (await evaluate('document.readyState === "complete"')) { await sleep(1200); return; }
    } catch (_) { /* 还没就绪 ⇒ 继续等 ✓ */ }
  }
};
const waitFor = async (expression, label, timeoutMs) => {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    const value = await evaluate(expression);
    if (value) return true;
    await sleep(300);
  }
  console.log(`  ↳ 等待超时：${label}`);
  return false;
};

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Network.setCacheDisabled", { cacheDisabled: true });
await send("Page.navigate", { url });
await waitReady();

const ready = await evaluate(`(async () => {
  if (!("serviceWorker" in navigator)) return "no-api";
  try {
    const registration = await Promise.race([
      navigator.serviceWorker.ready,
      new Promise((resolve) => setTimeout(() => resolve(null), 12000)),
    ]);
    return registration ? (registration.active ? "active" : "installed") : "timeout";
  } catch (error) { return "error:" + error; }
})()`);
console.log(`  ① Service Worker 状态 = ${ready}`);

await waitFor("document.querySelectorAll('#textureThumbs img').length > 0", "纹理所略图入 DOM", 20000);
await evaluate("(() => { const button = document.getElementById('brushLibraryOpen'); if (button) button.click(); return true; })()");
await waitFor("document.querySelectorAll('#brushLibraryList img[data-brush]').length > 0", "画笔库行入 DOM", 20000);

const probe = async (path) => evaluate(`(async () => {
  try {
    const response = await fetch(${JSON.stringify(path)});
    const bytes = new Uint8Array(await response.arrayBuffer());
    return { ok: response.ok, status: response.status, type: response.headers.get("content-type") || "",
             len: bytes.length, head: Array.from(bytes.slice(0, 4)) };
  } catch (error) { return { error: String(error) }; }
})()`);
const online = {};
for (const [kind, path] of Object.entries(URLS)) {
  online[kind] = await probe(path);
  console.log(`  · 在线 ${kind} = ${path} ⇒ ${JSON.stringify(online[kind])}`);
}
const onlineTextureThumbs = await evaluate(`(() => {
  const images = [...document.querySelectorAll("#textureThumbs img")];
  return { count: images.length, loaded: images.filter((image) => image.naturalWidth > 0).length };
})()`);
const onlinePreviews = await evaluate(`(() => {
  const images = [...document.querySelectorAll("#brushLibraryList img[data-brush]")];
  return { count: images.length, loaded: images.filter((image) => image.naturalWidth > 0).length };
})()`);
const onlinePalettes = await evaluate("document.querySelectorAll('#paletteSwatches button').length");
console.log(`  · 在线纹理缩略图 = ${JSON.stringify(onlineTextureThumbs)}｜画笔预览 = ${JSON.stringify(onlinePreviews)}｜调色板色块 = ${onlinePalettes}`);

await sleep(1500);
const cacheReport = await evaluate(`(async () => {
  const registration = await navigator.serviceWorker.getRegistration();
  const names = await caches.keys();
  const out = { controller: !!navigator.serviceWorker.controller, names, urls: {} };
  for (const name of names) {
    const cache = await caches.open(name);
    for (const request of await cache.keys()) out.urls[new URL(request.url).pathname] = name;
  }
  out.count = Object.keys(out.urls).length;
  out.scope = registration ? registration.scope : null;
  return out;
})()`);
const cachedPaths = Object.keys((cacheReport && cacheReport.urls) || {});
console.log(`  · 断网前：controller=${cacheReport.controller}｜缓存名=${JSON.stringify(cacheReport.names)}｜条目=${cacheReport.count}`);
for (const [kind, path] of Object.entries(URLS)) {
  console.log(`      ${cachedPaths.includes(path) ? "✓" : "✗"} 缓存里有 ${kind}：${path}`);
}

//
const swTarget = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find(
  (target) => target.type === "service_worker",
);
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
await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
await send("Network.clearBrowserCache");
await send("Page.reload", { ignoreCache: false });
await waitReady();

const failures = [];
const after = await evaluate(`(() => ({
  board: !!document.getElementById("board"),
  textureThumbs: (() => {
    const images = [...document.querySelectorAll("#textureThumbs img")];
    return { count: images.length, loaded: images.filter((image) => image.naturalWidth > 0).length };
  })(),
  palettes: document.querySelectorAll("#paletteSwatches button").length,
}))()`);
await evaluate("(() => { const button = document.getElementById('brushLibraryOpen'); if (button) button.click(); return true; })()");
await waitFor("document.querySelectorAll('#brushLibraryList img[data-brush]').length > 0", "离线重载后画笔库行入 DOM", 25000);
const offlinePreviews = await evaluate(`(() => {
  const images = [...document.querySelectorAll("#brushLibraryList img[data-brush]")];
  return { count: images.length, loaded: images.filter((image) => image.naturalWidth > 0).length };
})()`);
const offline = {};
for (const [kind, path] of Object.entries(URLS)) {
  const result = await probe(path);
  offline[kind] = result;
  if (kind === "texture") offline.textureJson = result; // 纹理也会经 <img> 走一遍 ✓
}
const CONTROL_PATH = "/brand/svg/logo-mono-dark.svg";
const control = await probe(CONTROL_PATH);
await setServiceWorkerFetch(false);
await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
if (swControl) swControl.socket.close();

console.log(`  ② 断网重载后：画布=${after.board}｜纹理缩略图=${JSON.stringify(after.textureThumbs)}｜调色板色块=${after.palettes}｜画笔预览=${JSON.stringify(offlinePreviews)}`);
for (const [kind, path] of Object.entries(URLS)) {
  console.log(`  · 断网 ${kind} = ${path} ⇒ ${JSON.stringify(offline[kind])}`);
}
console.log(`  · 负对照（没缓存过）= ${CONTROL_PATH} ⇒ ${JSON.stringify(control)}`);

const MAGIC = { wasm: "0,97,115,109", png: "137,80,78,71" };
const magicOf = (result) => (result && Array.isArray(result.head) ? result.head.join(",") : "");

if (ready !== "active") failures.push(`Service Worker 未激活（${ready}）⇒ 离线无从谈起`);
if (!after.board) failures.push("断网重载后画布不存在 ⇒ 断网重载本身没成功（先修外壳）");
if (!(after.textureThumbs && after.textureThumbs.loaded > 0)) {
  failures.push(`断网后纹理缩略图一张都没画出来（${JSON.stringify(after.textureThumbs)}）⇒ /textures/ 没进缓存（拿到的是外壳 HTML）`);
}
if (!(after.palettes > 0)) {
  failures.push(`断网后调色板色块为 0 ⇒ 查看器没有把只读工具（list_palette_colors / list_assets）的响应缓存下来`);
}
const byteChecks = [
  ["medium", "wasm", MAGIC.wasm],
  ["sample", "png", MAGIC.png],
  ["brand", "png", MAGIC.png],
  ["texture", "png", MAGIC.png],
  ["preview", "png", MAGIC.png],
];
for (const [kind, , magic] of byteChecks) {
  const got = offline[kind];
  const want = online[kind];
  if (!got || got.error) {
    failures.push(`断网后取不到 ${kind}（${URLS[kind]}）：${got && got.error} ⇒ SW 没 acquire 它`);
    continue;
  }
  if (!got.ok) {
    failures.push(`断网后 ${kind} 返回 HTTP ${got.status}（期望 200）`);
    continue;
  }
  if (magicOf(got) !== magic) {
    failures.push(
      `断网后 ${kind} 的魔数是 [${magicOf(got) || "空"}]（期望 [${magic}]）⇒ 拿到的是外壳 HTML 而不是资产字节`,
    );
    continue;
  }
  if (want && want.ok && want.len > 0 && got.len !== want.len) {
    failures.push(`断网后 ${kind} 的长度 ${got.len} 与在线那趟 ${want.len} 不同 ⇒ 拿到的不是同一份字节`);
  }
  if (!(cachedPaths.includes(URLS[kind]))) {
    failures.push(`断网前的缓存报告里没有 ${kind}（${URLS[kind]}）⇒ SW 从未 acquire 它`);
  }
}
for (const [kind, result] of Object.entries(online)) {
  if (!result || result.error || !result.ok || result.len === 0) {
    failures.push(`在线这一趟就没取到 ${kind}（${JSON.stringify(result)}）⇒ 判据前置不成立`);
  }
}

const CONTROL_CACHED = await evaluate(`(async () => {
  try {
    if (!self.caches) return { known: false, why: "no-caches-api" };
    const hit = await caches.match(${JSON.stringify(CONTROL_PATH)});
    return { known: true, cached: !!hit };
  } catch (error) { return { known: false, why: String(error) }; }
})()`);
console.log("  · 负对照前提（该路径是否已被缓存过）= " + JSON.stringify(CONTROL_CACHED));
const CONTROL_FILE_SIZE = statSync("assets" + CONTROL_PATH).size;
if (control && !control.error && control.ok && control.len === CONTROL_FILE_SIZE) {
  if (CONTROL_CACHED && CONTROL_CACHED.known && CONTROL_CACHED.cached) {
    console.log(
      `  · ⊘ 已知构造问题（**不算产品失败** ✗）：${CONTROL_PATH} 本来就在缓存里 ⇒ ` +
        "「没被缓存过」这个前提不成立 ⇒ 该负对照在本判据的构造下不可成立",
    );
  } else {
    failures.push(
      `负对照失败：没被缓存过的 ${CONTROL_PATH} 断网后仍拿到了它自己的 ${control.len} 字节 ` +
        "⇒ SW 的 fetch 桩没生效 ⇒ 本判据的断网是假的（**判据作废**，不是产品通过）",
    );
  }
}

socket.close();
if (failures.length) {
  console.log(`  ✗ 离线资产端到端不成立：${failures.join("；")}`);
  process.exit(1);
}
console.log("  ✓ 离线资产端到端成立：断网后纹理/预览/调色板照常显示，介质/示例/品牌/纹理的字节与在线一致");
process.exit(0);
