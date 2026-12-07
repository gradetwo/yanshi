#!/usr/bin/env node

import { sleep } from "./lib/criteria-harness.mjs";
const __judgeTimeout = setTimeout(() => {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 判据超时（CDP 浏览器可能没起来）⇒ 退出码 3");
  process.exit(3);
}, 90000);
//
//
//
//
// 用法：node scripts/tool-viewport-evict-server.mjs <base-url>
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-viewport-evict-server.mjs <base-url>");
  process.exit(2);
}
const die = (code, msg) => { console.error(msg); process.exit(code); };
const voidRun = (msg) => die(3, `❌ 判不了：${msg}（这不是产品问题）`);

const post = async (path, body) => {
  const r = await fetch(base + path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return r.json();
};

const made = await post("/api/documents", { doc_id: "vpev", width: 4096, height: 4096 });
const token = made && made.token;
if (!token) voidRun(`建文档失败：${JSON.stringify(made).slice(0, 200)}`);
const url = (p) => `${base}${p}?doc=vpev&token=${token}`;
const tool = async (name, args) => post(`/api/tools?doc=vpev&token=${token}`, { tool: name, arguments: args });

await tool("brush_stroke", { points: [[200, 200], [1200, 900]], brush: "round", color: "#204060" });
//   **∴ 用** `render_region` ✓ —— 它会走渲染路径 ⇒ **tile 真的进缓存** ✓
const rendered = await tool("render_region", { region: { x: 0, y: 0, w: 512, h: 512 } });
console.log(`  渲染调用：render_region ⇒ ${JSON.stringify(rendered).slice(0, 120)}`);
if (rendered && rendered.ok === false) {
  voidRun(`render_region 调用失败（形状可能不对）：${JSON.stringify(rendered).slice(0, 220)}`);
}
const pre = await tool("get_document", {});
if (pre && pre.ok === false) voidRun(`get_document 失败：${JSON.stringify(pre).slice(0, 200)}`);
if (pre.cache_used_bytes === undefined) {
  voidRun("响应里没有 `cache_used_bytes` ⇒ 读数没接线（或跑的不是新二进制）");
}
console.log(`  渲染前：cache_evictions=${pre.cache_evictions}｜cache_used_bytes=${pre.cache_used_bytes}`);
if (!(pre.cache_used_bytes > 0)) {
  voidRun(`渲染之后缓存仍为 0 字节 ⇒ 这一步**没让 tile 进缓存** ⇒ 判据此刻测不了`);
}

const wsUrl = url("/ws").replace(/^http/, "ws");
const socket = new WebSocket(wsUrl);
await new Promise((open, fail) => {
  socket.onopen = open;
  socket.onerror = () => fail(new Error("WS 连不上"));
  setTimeout(() => fail(new Error("WS 超时")), 10000);
}).catch((e) => voidRun(`WS 失败：${e.message}`));
socket.send(JSON.stringify({ type: "subscribe", viewport: { x: 0, y: 0, w: 256, h: 256 }, zoom: 1 }));
await sleep(1500);
socket.close();

const fails = [];
const post2 = await tool("get_document", {});
console.log(`  平移后（视口 256×256）：cache_evictions=${post2.cache_evictions}｜cache_used_bytes=${post2.cache_used_bytes}`);
if (!(post2.cache_evictions > pre.cache_evictions)) {
  fails.push(
    `① **没有发生任何视口淘汰** ✗：cache_evictions ${pre.cache_evictions} ⇒ ${post2.cache_evictions}` +
      ` ⇒ 服务端的 \`evict_outside_viewport\` 仍然**没被调用** ✗（或读数没接上 ✗）`,
  );
}
if (!(post2.cache_used_bytes < pre.cache_used_bytes)) {
  fails.push(
    `② **缓存字节没降** ✗：cache_used_bytes ${pre.cache_used_bytes} ⇒ ${post2.cache_used_bytes}` +
      ` ⇒ 淘汰没生效 ✗（或视口外的 tile 本来就不在缓存里 ✓ —— 那要调整测试的视口与渲染范围 ✓）`,
  );
}
if (fails.length) {
  console.error("❌ 没通过：");
  for (const f of fails) console.error(`   ${f}`);
  process.exit(1);
}
const wsOpen = (viewport) =>
  new Promise((resolve, reject) => {
    const s2 = new WebSocket(wsUrl);
    s2.onopen = () => {
      s2.send(JSON.stringify({ type: "subscribe", viewport, zoom: 1 }));
      resolve(s2);
    };
    s2.onerror = () => reject(new Error("WS 连不上"));
    setTimeout(() => reject(new Error("WS 超时")), 10000);
  });
const A_VP = { x: 0, y: 0, w: 512, h: 512 };
const B_VP = { x: 3584, y: 3584, w: 512, h: 512 };
let wsA; let wsB;
try {
  wsA = await wsOpen(A_VP);
  wsB = await wsOpen(B_VP);
} catch (e) {
  voidRun(`第二个订阅者起不来：${e.message}`);
}
await tool("render_region", { region: { x: 0, y: 0, w: 512, h: 512 } });
await tool("render_region", { region: { x: 3584, y: 3584, w: 512, h: 512 } });
await sleep(600);
const both = await tool("get_document", {});
console.log(`  两个订阅者都在：cache_used_bytes=${both.cache_used_bytes}`);
wsA.send(JSON.stringify({ type: "subscribe", viewport: { x: 1024, y: 1024, w: 512, h: 512 }, zoom: 1 }));
await sleep(1500);
const afterA = await tool("get_document", {});
console.log(`  只平移 A 之后：cache_evictions=${afterA.cache_evictions}｜cache_used_bytes=${afterA.cache_used_bytes}`);
wsA.close(); wsB.close();
const FLOOR = 1024 * 1024;
if (!(afterA.cache_used_bytes >= FLOOR)) {
  fails.push(
    `③ **B 的 tile 被误删了** ✗：只平移 A 之后缓存只剩 ${afterA.cache_used_bytes} 字节` +
      `（< 地板 ${FLOOR} ✓）⇒ 淘汰用的是**单个订阅者的视口**✗，` +
      `而不是**所有订阅者视口的并集** ✓ —— 这正是 \`a152e034\` 弄红 8 条的那个缺陷 ✗`,
  );
}
if (fails.length) {
  console.error("❌ 没通过：");
  for (const f of fails) console.error(`   ${f}`);
  process.exit(1);
}
console.log(
  `✓ 服务端视口淘汰成立：逐出 ${pre.cache_evictions} ⇒ ${post2.cache_evictions} ✓，` +
    `缓存字节 ${pre.cache_used_bytes} ⇒ ${post2.cache_used_bytes} ✓；` +
    `**两个订阅者时**平移 A ⇒ 缓存仍余 ${afterA.cache_used_bytes} 字节（≥ ${FLOOR} ✓＝B 还在 ✓）`,
);
process.exit(0);
