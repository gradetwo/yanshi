#!/usr/bin/env node
//
//
import { readFileSync } from "node:fs";

const [base] = process.argv.slice(2);
if (!base) {
  console.error("用法: node scripts/tool-sample-colors-batch.mjs <base-url>");
  process.exit(3);
}
const boot = await fetch(`${base}/api/documents`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: `sample_colors_${Date.now()}`, width: 300, height: 300 }),
});
const bootBody = await boot.json().catch(() => ({}));
const doc = bootBody.doc ?? bootBody.doc_id ?? `sample_colors_${Date.now()}`;
const token = bootBody.token;
if (!token) {
  console.log(`  ✗ 建文档失败（拿不到 token）：${JSON.stringify(bootBody).slice(0, 140)}`);
  process.exit(3);
}
const url = (name) => `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
const call = async (name, args) => {
  const started = process.hrtime.bigint();
  const reply = await fetch(url(name), { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args) });
  const body = await reply.json();
  const ms = Number(process.hrtime.bigint() - started) / 1e6;
  return { body, ms };
};

// 铺底 ＋ 一笔，让取到的颜色有区分度
await call("create_layer", { layer_id: "sc_L", name: "sc_L" });
await call("fill_region", { layer_id: "sc_L", shape: { type: "rect", x: 0, y: 0, w: 300, h: 300 }, color: { r: 40, g: 90, b: 140, a: 255 } });
await call("brush_stroke", { layer_id: "sc_L", brush: "100%_Opaque", color: { r: 200, g: 50, b: 30, a: 255 }, points: [[40, 150, 1], [260, 150, 1]], size: 40, preview: false });

// 50 个**聚集**在 40×40 内的点
const points = [];
for (let i = 0; i < 1600; i += 1) points.push([100 + (i % 40) * 2, 100 + Math.floor(i / 40) * 2]);

const median = (xs) => {
  const sorted = [...xs].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
};

const batchTimes = [];
const singleTimes = [];
const ROUNDS = 6;
for (let round = 0; round < ROUNDS; round += 1) {
  const batch = await call("sample_colors", { points });
  const half = points.slice(0, 50);
  if (batch.body.ok !== true) {
    console.log(`  ✗ sample_colors 返回 ok!=true：${JSON.stringify(batch.body).slice(0, 140)}`);
    process.exit(1);
  }
  batchTimes.push(batch.ms);
  const started = process.hrtime.bigint();
  for (const [x, y] of half) {
    const one = await call("sample_color", { x, y });
    if (one.body.ok !== true) { console.log(`  ✗ sample_color 在 (${x},${y}) 失败`); process.exit(1); }
  }
  singleTimes.push(Number(process.hrtime.bigint() - started) / 1e6);
}

const small = points.slice(0, 100);
const smallTimes = [];
for (let round = 0; round < ROUNDS; round += 1) {
  const r = await call("sample_colors", { points: small });
  if (r.body.ok !== true) { console.log("  ✗ sample_colors（10 点）失败"); process.exit(1); }
  smallTimes.push(r.ms);
}
const batchMs = median(batchTimes);
const smallMs = median(smallTimes);
const scale = batchMs / smallMs;
console.log(`  100 点 ⇒ **${smallMs.toFixed(1)} ms**｜1600 点 ⇒ **${batchMs.toFixed(1)} ms**｜**规模比 = ${scale.toFixed(2)}×**（线性会是 16×）`);
const singleMs = median(singleTimes);
const ratio = batchMs / singleMs;
console.log(`  ${ROUNDS} 轮交替，取中位数 ✓`);
console.log(`  sample_colors（50 点，一次）  ⇒ **${batchMs.toFixed(1)} ms**`);
console.log(`  50 次 sample_color            ⇒ **${singleMs.toFixed(1)} ms**`);
//   ⇒ **∴ 真正承重的是下面的 `region_render_calls === 1` ✗**（**∴ 语义 ✓**）
console.log(`  （参考）比值 = ${ratio.toFixed(3)}×（墙钟比，只作观察；门槛已换成语义计数）`);
//
//
//
const smallTimings = (await call("sample_colors", { points: small })).body?.timings ?? {};
const bigTimings = (await call("sample_colors", { points })).body?.timings ?? {};
let bad = 0;
const callsSmall = smallTimings.region_render_calls;
const callsBig = bigTimings.region_render_calls;
console.log(`  区域渲染次数：100 点 ⇒ **${callsSmall}**｜1600 点 ⇒ **${callsBig}**（**必须都是 1**）`);
if (callsSmall !== 1 || callsBig !== 1) {
  console.log("  ✗ 区域渲染次数不是 1 ⇒ sample_colors 内部按点渲染了（点数越多次数越多）");
  process.exit(1);
}
//
// ⇒ **∴ 现在记到 `Phase::Render`**✗ ⇒ **∴ 守恒 ✓**：`other_ms` 43.0 → **0.019**、`render_ms` 0 → **40.325** ✓
//   ⇒ **∴ ① `render_ms > 0`**✗（**∴ 它计了时间就一定 > 0 ✓，与机器快慢无关 ✓**）
//   ⇒ **∴ ② `other_ms < render_ms`**✗（**∴ 计时**盖住了**原来在 other 的那块 ✓）**
const callsExtra = bigTimings.render_ms;
const otherExtra = bigTimings.other_ms;
const rendered = typeof callsExtra === "number" && callsExtra > 0;
console.log(`  ${rendered ? "✓" : "✗"} 取色时那次区域渲染**被计时**了（render_ms = ${callsExtra}）`);
if (!rendered) bad += 1;
// **∴ 不加"other < render"那条 ✗**：**∴ 它只在**大画布 ＋ 多对象**时才成立 ✓**
//   ⇒ **∴ 实测 600×1066／2000 对象 ✓**：`other` 43.0 → **0.019**、`render` 0 → **40.325** ✓（**∴ 守恒 ✓**）
//   ⇒ **∴ 而在 320×240 小画布上 `other`(4.5) > `render`(3.0) ✗** ⇒ **∴ 那条断言会**随构型变**✗**
console.log(`  （参考）other_ms = ${otherExtra}｜render_ms = ${callsExtra}`);

console.log(`  （参考）100 点 ${smallMs.toFixed(1)} ms｜1600 点 ${batchMs.toFixed(1)} ms｜规模比 ${scale.toFixed(2)}×`);
console.log("  ✓ sample_colors 一次只向渲染层要**一次**区域（与点数无关）⇒ 不是逐点渲染");
if (bad) { console.log(`  ✗ 有 ${bad} 处不满足`); process.exit(1); }
