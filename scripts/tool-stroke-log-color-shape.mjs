#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//     （变异）⇒ 本条判据**仍然绿** ✗** ⇒ **∴ 因为新 atom 存进存储时**本来就是对象**✓

import { readFileSync } from "node:fs";

const [base] = process.argv.slice(2);
if (!base) { console.error("用法: node scripts/tool-stroke-log-color.mjs <base-url>"); process.exit(3); }

const boot = await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: `stroke_log_color_${Date.now()}`, width: 200, height: 200 }),
});
const bootBody = await boot.json().catch(() => ({}));
const token = bootBody.token;
if (!token) { console.log(`  ✗ 建文档失败：${JSON.stringify(bootBody).slice(0, 140)}`); process.exit(3); }
const doc = bootBody.doc ?? bootBody.doc_id ?? "stroke_log_color";

const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args ?? {}) });
  return await reply.json();
};

await call("create_layer", { layer_id: "slc_L", name: "slc_L" });
await call("brush_stroke", {
  layer_id: "slc_L", brush: "100%_Opaque", color: { r: 120, g: 60, b: 30, a: 255 },
  points: [[40, 40, 1], [160, 40, 1]], size: 24, preview: false,
});
await call("brush_stroke", {
  layer_id: "slc_L", brush: "100%_Opaque", color: { r: 30, g: 90, b: 150, a: 255 },
  points: [[40, 120, 1], [160, 120, 1]], size: 24, preview: false,
});

const log = await call("get_stroke_log", { layer_id: "slc_L", limit: 100 });
if (log.ok !== true) { console.log(`  ✗ get_stroke_log 失败：${JSON.stringify(log).slice(0, 140)}`); process.exit(1); }
const entries = log.entries ?? [];
if (entries.length === 0) { console.log("  ✗ 一条 stroke 都没有 ⇒ 判据无意义 ✗"); process.exit(3); }

const shapes = new Map();
for (const entry of entries) {
  const color = entry.color;
  const kind = Array.isArray(color) ? "array" : (color && typeof color === "object" ? "object" : String(color));
  shapes.set(kind, (shapes.get(kind) ?? 0) + 1);
}
const summary = [...shapes.entries()].map(([k, v]) => `${k}:${v}`).join(" ");
console.log(`  读到 ${entries.length} 条｜color 形状 ⇒ ${summary}`);

let bad = 0;
if (shapes.size !== 1) {
  console.log(`  ✗ color 有 ${shapes.size} 种形状（${summary}）⇒ 调用方必须分支处理 ✗`);
  bad += 1;
} else if (!shapes.has("object")) {
  console.log(`  ✗ color 全是 ${[...shapes.keys()][0]} ⇒ 必须是对象 {r,g,b,a} ✗`);
  bad += 1;
} else {
  console.log("  ✓ color 全是对象 {r,g,b,a}");
}
const first = entries[0]?.color;
const keysOk = first && typeof first === "object" && !Array.isArray(first)
  && ["r", "g", "b", "a"].every((k) => typeof first[k] === "number");
console.log(`  ${keysOk ? "✓" : "✗"} 首条含 r/g/b/a 四个数字 ⇒ ${JSON.stringify(first)}`);
if (!keysOk) bad += 1;

if (bad) { console.log(`  ✗ ${bad} 处不符（get_stroke_log 的 color 契约）`); process.exit(1); }
console.log("  ✓ get_stroke_log 的 color 形状统一");
