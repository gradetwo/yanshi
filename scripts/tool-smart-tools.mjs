#!/usr/bin/env node
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-smart-tools.mjs <base-url>"); process.exit(2); }
const doc = `st-${process.pid}-${Date.now() % 100000}`;
trackTemp(mkdtempSync(join(tmpdir(), "smart-tools-")));
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 300, height: 300 }),
})).json();
const token = created.token;
if (!token) { console.error("判据自身前提不成立：拿不到 token（不是产品问题）"); process.exit(3); }
const call = (tool, args) => fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ tool, arguments: args }),
}).then((r) => r.json());

await call("create_layer", { layer_id: "p", name: "p" });
const failures = [];
const A = [0.86, 0.24, 0.16, 1.0];
const B = [0.16, 0.24, 0.86, 1.0];
const shape = { type: "rect", x: 40, y: 40, w: 140, h: 100 };

const cases = [
  ["smart_fill", { layer_id: "p", shape, brush: "2B_pencil", color: A }, "strokes"],
  ["smart_blend", { layer_id: "p", shape, color_a: A, color_b: B }, "pass1_lines"],
  ["smart_glaze", { layer_id: "p", shape, color: A }, "layers"],
  ["smart_edge_soften", { layer_id: "p", shape }, "edge_points"],
];

for (const [tool, args, key] of cases) {
  const before = await call("list_atoms", { limit: 1 });
  const maxSeq = (before.atoms ?? []).reduce((m, a) => Math.max(m, Number(a.seq)), 0);
  const r = await call(tool, args);
  const added = await call("list_atoms", { limit: 500, since_seq: maxSeq });
  const grew = Number(added.count) > 0;
  const hasKey = key in r;
  console.log(`  ${tool} ⇒ ok=${r.ok}｜新增 ${added.count} 个原子（since_seq=${maxSeq}）｜有 ${key}=${hasKey}｜failed=${r.failed}`);
  if (r.ok !== true) failures.push(`${tool} 失败 ⇒ ${JSON.stringify(r.context || {}).detail} ✗`);
  if (!grew) failures.push(`${tool} 没新增原子（since_seq=${maxSeq} 之后 0 个）⇒ 只解析了参数没落笔 ✗`);
  if (!hasKey) failures.push(`${tool} 的返回里没有 ${key} ⇒ 形状信息缺失 ✗`);
  if (r.failed !== undefined && Number(r.failed) !== 0) failures.push(`${tool} 的 failed=${r.failed}，应 0 ✗`);
}

if (failures.length) { console.log("  ✗ " + failures.join("；")); process.exit(1); }
console.log("  ✓ 四个 smart 工具都真落笔、都带形状字段、failed 都是 0");
