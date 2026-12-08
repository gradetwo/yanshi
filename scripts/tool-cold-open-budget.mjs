#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//     —— **变异** ✗：**把该开关忽略掉（仍然建图）⇒ 必红 ✓**；
//  ② **随后要 256 ⇒ 必须在合理预算内给出** ✓（**不得永远拿不到图 ✗**）。
// **∴ 成对 ✓**：① 守"要快能快"✓；② 守"要图能有"✓。
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { mkdtempSync, writeFileSync } from "node:fs";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
const [, , BASE, PROJECT_ARG, BUDGET_ARG] = process.argv;
const __b = Number(BUDGET_ARG);
const BUDGET_MS = Number.isFinite(__b) && __b > 0 ? __b : 50;
let PROJECT = PROJECT_ARG;
if (!PROJECT || !existsSync(PROJECT)) {
  const tmp = join(trackTemp(mkdtempSync(join(tmpdir(), "cold-open-"))), "p.yanshi.json");
  const madeDoc = "cold_" + Date.now().toString(36);
  const made = await (await fetch(`${BASE}/api/documents`, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: madeDoc, width: 256, height: 256 }) })).json();
  const madeToken = made.token;
  await fetch(`${BASE}/api/tools/create_layer?doc=${encodeURIComponent(madeDoc)}&token=${encodeURIComponent(madeToken)}`, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ layer_id: "L0", name: "L0" }) });
  await fetch(`${BASE}/api/tools/brush_stroke?doc=${encodeURIComponent(madeDoc)}&token=${encodeURIComponent(madeToken)}`, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ layer_id: "L0",
      brush: "100%_Opaque", size: 40, color: { r: 200, g: 100, b: 50, a: 255 },
      points: [[20, 20, 1.0], [120, 120, 1.0]] }) });
  const exported = await (await fetch(`${BASE}/api/tools/export_project?doc=${encodeURIComponent(madeDoc)}&token=${encodeURIComponent(madeToken)}`, { method: "POST",
    headers: { "content-type": "application/json" },
body: JSON.stringify({ include_bitmaps: true }) })).json();
const blobUrl = `${BASE}/api/blob/` + exported.blob_hash + `?doc=${encodeURIComponent(madeDoc)}&token=${encodeURIComponent(madeToken)}`;
  console.log("  · blobUrl=" + blobUrl.replace(/token=[^&]*/, "token=…"));
  const bytes = new Uint8Array(await (await fetch(blobUrl)).arrayBuffer());
  console.log("  · 自造包：export_project 报 bytes=" + exported.bytes
    + "｜blob=" + String(exported.blob_hash).slice(0, 20) + "…｜实取 " + bytes.length + " B");
  writeFileSync(tmp, bytes);
  PROJECT = tmp;
  console.log(`  ⊘ 未给工程包 ⇒ 自己造了一个：${tmp}（${bytes.length} B）`);
}
if (!BASE || !PROJECT) {
  console.error("用法: node tool-cold-open-budget.mjs <base> <project.yanshi> [budget_ms]");
  process.exit(2);
}
import { readFileSync } from "node:fs";
import { trackTemp } from "./lib/temp-dirs.mjs";
const budget = Number(BUDGET_MS);
let doc = "", token = "";
async function call(tool, args) {
  const r = await fetch(`${BASE}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args),
  });
  return await r.json();
}
function check(ok, what, detail) {
  console.log(`  ${ok ? "✓" : "✗"} ${what}（${detail}）`);
  return ok;
}
const begin = await (await fetch(`${BASE}/api/documents/import?begin=1`, { method: "POST" })).json();
await fetch(`${BASE}/api/documents/import?upload=${begin.upload_id}&offset=0`, {
  method: "POST", headers: { "content-type": "application/octet-stream" },
  body: readFileSync(PROJECT),
});
const IMPORT_DOC = "cold_import_" + Date.now().toString(36);
const fin = await (await fetch(`${BASE}/api/documents/import?upload=${begin.upload_id}`
  + `&finish=1&doc_id=${encodeURIComponent(IMPORT_DOC)}`, { method: "POST" })).json();
if (fin && fin.ok !== true) {
  console.error("✗ 导入失败：" + JSON.stringify(fin).slice(0, 200));
  process.exit(2);
}
doc = fin.doc_id || IMPORT_DOC; token = fin.token;
console.log(`  · 导入文档 doc=${doc}｜token=${String(token).slice(0, 8)}…`);
let t0 = Date.now();
const fast = await call("get_document", { preview_size: false });
const fastMs = Date.now() - t0;
const a = check(fastMs <= budget, `**\`preview_size:false\` 的首次读 ≤ ${budget} ms** ✓`,
  `${fastMs} ms｜preview_ms=${(fast.timings || {}).preview_ms}`);
t0 = Date.now();
const full = await call("get_document", { preview_size: 256 });
const fullMs = Date.now() - t0;
const thumb = (full.thumb_url || "").length > 0;
const b = check(thumb, "**随后要 256 ⇒ 必须真的给出图** ✓", `${fullMs} ms｜thumb=${thumb ? "有 ✓" : "无 ✗"}`);
console.log(`  结论：冷启动预算 ${a && b ? "**成立 ✓**" : "**未成立 ✗**"}`);
process.exit(a && b ? 0 : 1);
