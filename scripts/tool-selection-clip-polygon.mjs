#!/usr/bin/env node
//
//
//
// 用法：node scripts/tool-selection-clip-polygon.mjs <base-url>
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-selection-clip-polygon.mjs <base-url>");
  process.exit(2);
}
const DOC = "clip_poly_" + Date.now().toString(36);
const call = async (token, tool, args) =>
  (await fetch(base + "/api/tools/" + tool + "?doc=" + DOC + "&token=" + token, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  })).json();
const px = async (token, x, y) => {
  const reply = await call(token, "render_region", { region: { x: x, y: y, w: 1, h: 1 }, raw: true });
  const url = reply && (reply.raw_url || reply.rawUrl);
  if (!url) return null;
  const absolute = String(url).startsWith("http") ? String(url) : base + url;
  return Buffer.from(await (await fetch(absolute)).arrayBuffer());
};

const created = await (await fetch(base + "/api/documents", {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: DOC, width: 200, height: 150 }),
})).json();
if (!created || !created.token) {
  console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
  process.exit(3);
}
const token = created.token;
await call(token, "create_layer", { layer_id: "L1", name: "L1" });

const triangle = [[20, 20], [180, 20], [100, 130]];
const selection = await call(token, "create_selection", {
  selection_id: "poly", shape: { kind: "polygon", points: triangle },
});
console.log("  ① create_selection(polygon，**不给 bbox**) ⇒ ok=" + (selection && selection.ok));
if (!selection || selection.ok !== true) {
  console.error("❌ 判不了：多边形选区建不出来（" + JSON.stringify(selection).slice(0, 140) + "）⇒ 退出码 3");
  process.exit(3);
}

const probes = [[100, 60], [30, 60], [5, 140]];
const before = [];
for (const p of probes) before.push(await px(token, p[0], p[1]));
if (before.some((bytes) => !bytes)) {
  console.error("❌ 判不了：拿不到基线像素 ⇒ 退出码 3");
  process.exit(3);
}
const stroke = await call(token, "brush_stroke", {
  layer_id: "L1", object_id: "s1", brush: "100%_Opaque", size: 24,
  color: { r: 220, g: 40, b: 40, a: 255 }, points: [[10, 60], [190, 60]], clip_to_selection: "poly",
});
console.log("  ① brush_stroke(clip_to_selection=poly) ⇒ ok=" + (stroke && stroke.ok) + "｜" + JSON.stringify(stroke && stroke.context || {}).slice(0, 110));
if (!stroke || stroke.ok !== true) {
  console.error("❌ 判不了：笔触本身失败 ⇒ 退出码 3（**不许**拿「没落墨」当产品缺陷 ✗）");
  process.exit(3);
}
const after = [];
for (const p of probes) after.push(await px(token, p[0], p[1]));
const changed = probes.map((p, i) => !before[i].equals(after[i]));
console.log("  ① 三角形内、笔心 (100,60) 变了=" + changed[0] + "（需 true ✓）");
console.log("  ② 三角形外、仍在笔上 (30,60) 变了=" + changed[1] + "（需 false ✓ —— 若 true ⇒ 裁剪其实按矩形 ✗）");
console.log("  ③ 完全在外 (5,140) 变了=" + changed[2] + "（需 false ✓）");

const failures = [];
if (!changed[0]) failures.push("**三角形内、笔心上没落墨** ✗ ⇒ 判据无效（不能证明任何事 ✓）—— 先确认笔心取样确实在墨上 ✓");
if (changed[1]) failures.push("**三角形外、但仍在笔上的那点落了墨** ✗ ⇒ 裁剪其实按矩形（或 bbox）算 ⇒ 只覆盖矩形 ✓");
if (changed[2]) failures.push("完全在外的点也变了 ✗");
if (failures.length) {
  console.error("❌ " + failures.length + " 项没成立：");
  for (const item of failures) console.error("   · " + item);
  process.exit(1);
}
console.log("✓ 纯点列多边形可裁剪 ✓：内落墨 ✓、三角形外零变化 ✓");
