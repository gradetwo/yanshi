#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//   ⇒ **∴ 变异**：去掉新加的 `rect`／`ellipse` 分支 ⇒ 那两个必红 ✓
import { readFileSync } from "node:fs";

const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-selection-shapes.mjs <base> <doc> <token>");
  process.exit(3);
}
const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args) });
  return await reply.json();
};
const SHAPES = {
  rect: { kind: "rect", x: 60, y: 60, width: 80, height: 80 },
  ellipse: { kind: "ellipse", cx: 100, cy: 100, rx: 40, ry: 40 },
  polygon: { kind: "polygon", points: [[60, 60], [140, 60], [140, 140], [60, 140]] },
};
await call("create_layer", { layer_id: "sel_L", name: "sel_L" });

let bad = 0;
for (const [kind, shape] of Object.entries(SHAPES)) {
  const id = `sel_${kind}`;
  const created = await call("create_selection", { selection_id: id, shape });
  if (created.ok !== true) { console.log(`  ✗ ${kind}: create_selection 失败 ${JSON.stringify(created).slice(0, 120)}`); bad += 1; continue; }
  const listed = await call("list_selections", {});
  const visible = (listed.selections ?? []).some((s) => s.selection_id === id);
  const clipped = await call("brush_stroke", {
    layer_id: "sel_L", brush: "100%_Opaque",
    color: { r: 10, g: 10, b: 10, a: 255 },
    points: [[20, 100, 1], [180, 100, 1]],
    clip_to_selection: id, preview: false,
  });
  const ok = clipped.ok === true;
  const detail = ok ? "" : `｜${String((clipped.context ?? {}).detail ?? "").slice(0, 90)}`;
  console.log(`  ${ok ? "✓" : "✗"} ${kind}：create ✓／list ${visible ? "看得见 ✓" : "**看不见** ✗"}／**clip ${ok ? "ok" : "失败"}**${detail}`);
  if (!ok) bad += 1;
}
if (bad) { console.log(`  ✗ ${bad} 种形状的选区不能用来裁剪（§13 幽灵选区）`); process.exit(1); }
console.log("  ✓ 三种形状（rect／ellipse／polygon）的选区都能用来裁剪");
