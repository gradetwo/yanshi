#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//      **变异**：把"点数 < 2 就拒"那条校验去掉 ⇒ `ok` 变 `true` ⇒ **判据红** ✓。
//   ② **两点必须照常画出** ✓（**防作弊** ✗）：否则"一律拒绝笔触"也能让 ① 通过 ✓，而产品就废了 ✓。

import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-single-point-rejected.mjs <base-url>");
  process.exit(2);
}

const failures = [];
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
};

const doc = "single-point-" + Date.now().toString(36);
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 1024, height: 768 }),
})).json();
if (!created.token) {
  console.error("✗ 前置不成立：建不出文档 ⇒ " + JSON.stringify(created).slice(0, 160));
  process.exit(2);
}
const token = created.token;
const call = async (tool, args) =>
  (await fetch(`${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  })).json();

const layer = await call("create_layer", { layer_id: "L1" });
if (layer.ok !== true) {
  console.error("✗ 前置不成立：建不出图层 ⇒ " + JSON.stringify(layer).slice(0, 160));
  process.exit(2);
}

const stroke = (id, points, size) => ({
  layer_id: "L1", object_id: id, brush: "100%_Opaque", size, color: { r: 0, g: 0, b: 0, a: 255 },
  preview: false, points,
});

for (const size of [8, 20, 40]) {
  const r = await call("brush_stroke", stroke("one" + size, [[300, 300, 1]], size));
  const code = r.error_code || r.error || null;
  console.log(`  size ${String(size).padStart(2)} 单点 ⇒ ok=${r.ok}｜error_code=${code}`);
  check(r.ok === true, `size ${size} 的**单点**现在应当**落下**（自动展开 ✓）`, "ok=" + r.ok);
  check(code === null, `落墨时不该有 error_code`, "error_code=" + code);
}

{
  const r = await call("brush_stroke", stroke("short", [[300, 300, 1], [305, 305, 1]], 400));
  const warnText = (r.warnings || []).join(" ");
  console.log(`  两点 5px ＋ size 400 ⇒ ok=${r.ok}｜painted=${r.painted_pixels}｜提示：${warnText.slice(0, 80)}`);
  check(r.ok === true, "短路径现在应当兜底成功（反馈期 1：不再因撑不满间距而拒绝 ✓）", "ok=" + r.ok);
  check(Number(r.painted_pixels || 0) > 0, "短路径兜底后必须真的落墨 ✓", "painted=" + r.painted_pixels);
  check(/dab 间距/.test(warnText), "短路径回执必须带兜底提示（说清 dab 间距 ✓）", warnText.slice(0, 120));
}
{
  const r = await call("brush_stroke", {
    layer_id: "L1", object_id: "transparent", brush: "100%_Opaque", size: 40,
    color: { r: 0, g: 0, b: 0, a: 0 }, preview: false,
    points: [[300, 300, 1], [400, 300, 1]],
  });
  const code = r.error_code || r.error || null;
  const text = JSON.stringify(r.context || r);
  console.log(`  color.a=0 ⇒ ok=${r.ok}｜error_code=${code}`);
  check(r.ok === false, "有效 opacity 为 0 时必须仍然报错（不许静默成功 ✓）", "ok=" + r.ok);
  check(code !== null && String(code).length > 0, "报错必须带非空 error_code ✓", "error_code=" + code);
  check(/opacity/.test(text), "报错必须说清**真实根因**（opacity 为 0 ✓）", text.slice(0, 120));
}

const two = await call("brush_stroke", stroke("two", [[400, 400, 1], [450, 400, 1]], 12));
console.log(`  两点（相距 50px） ⇒ ok=${two.ok}｜painted=${two.painted_pixels}｜tiles=${two.dirty_tiles}`);
check(two.ok === true, "**两点**笔触必须照常被接受（ok === true）", "ok=" + two.ok);
check(Number(two.painted_pixels || 0) > 0, "**两点**笔触必须真的画出像素（painted_pixels > 0）",
  "painted_pixels=" + two.painted_pixels);

console.log("");
if (failures.length) {
  console.error(`结论：单点校验不合格 ✗（${failures.length} 条）`);
  for (const f of failures) console.error("   - " + f);
  process.exit(1);
}
console.log("结论：✓ 单点自动展开落墨、短路径兜底落墨、真落不下（opacity 0）时响亮报错、两点照常画出（语义边界判据，与像素数/耗时无关）");
process.exit(0);
