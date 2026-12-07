#!/usr/bin/env node
//
//   `medium_stroke` 接受 6 个介质名（oil/watercolor/marker/pencil/pixel/example），
//   而 `medium_brush_keywords` 的 match **只有 5 个臂**（oil/watercolor/sketch/ink/pastel）
//
//
//   必须**严格小于**「不带 medium」的支数（否则说明没筛）。
//
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-medium-filter-covers-all.mjs <base-url>"); process.exit(2); }
const doc = `medf-${process.pid}-${Date.now() % 100000}`;
trackTemp(mkdtempSync(join(tmpdir(), "medium-filter-")));
let created;
try {
  created = await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 64, height: 64 }),
  })).json();
} catch (error) {
  console.error(`  ⊘ 不可判：连不上服务（判据前提不成立，不是产品问题）：${String(error).slice(0, 80)}`);
  process.exit(3);
}
if (!created?.token) { console.error("  ⊘ 不可判：建文档失败（判据前提不成立）"); process.exit(3); }
const call = (tool, args) => fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${created.token}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify(args),
}).then((r) => r.json());

const caps = await call("list_engine_capabilities", {});
//   `example` 在 `assets/brushes/*.myb` 里**一个笔刷都没有**（实测 0 支）
const names = [...(caps?.mediums ?? [])];
if (!names.length) { console.error("  ⊘ 不可判：拿不到 mediums（判据前提不成立）"); process.exit(3); }
const all = await call("list_brushes", {});
const total = (all.brushes ?? []).length;
if (total === 0) { console.error("  ⊘ 不可判：不带 medium 时返回 0 支（判据前提不成立）"); process.exit(3); }

const bad = [];
for (const m of names) {
  const r = await call("list_brushes", { medium: m });
  const n = (r.brushes ?? []).length;
  const effective = r.ok === true && n > 0 && n < total;
  console.log(`  ${m.padEnd(12)} ok=${r.ok}｜笔刷=${n}/${total}${effective ? "" : "  ← 没筛选！"}`);
  if (!effective) bad.push(`${m}: ${n}/${total}`);
}
if (bad.length) {
  console.log(`  ✗ mediums 里有 ${bad.length} 个名字**没在筛选**（应为严格小于 ${total}）：${bad.join("；")}`);
  process.exit(1);
}
console.log(`  ✓ mediums 的 ${names.length} 个名字都真的在筛选（都不等于全部 ${total} 支）`);
