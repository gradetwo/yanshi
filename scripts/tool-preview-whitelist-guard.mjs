#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **背景** ✓：`finish_mutation` 对**不改像素**的原子（保守白名单 ✓）跳过渲染 ✓ 并复用最近一次
// 预览地址 ✓ ⇒ 实测 8K 新建空层 **7759.5 → 1.2 ms ≈ 6000×** ✓（第 240 轮 ✓）。
// **∴ 但"跳过"必须有守卫** ✗ —— 否则某天白名单写宽了 ⇒ **画面不更新却报 ok** ✗（正是"撒谎" ✓）。
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { readFileSync, existsSync } from "node:fs";
const [, , BASE_ARG, PROJECT_ARG] = process.argv;
const BASE = BASE_ARG;
const DEFAULT_PROJECT = "exports/demo.yanshi";
const PROJECT = PROJECT_ARG && existsSync(PROJECT_ARG) ? PROJECT_ARG : DEFAULT_PROJECT;
if (!BASE) {
  console.error("用法: node tool-preview-whitelist-guard.mjs <base> [project.yanshi]");
  process.exit(2);
}
if (PROJECT !== PROJECT_ARG) {
  console.error(`  ⓘ 第二个参数不是已存在的工程文件（运行器的约定是 <base-url> <doc> <token>）⇒ 用默认工程：${DEFAULT_PROJECT}`);
}
if (!existsSync(PROJECT)) {
  console.error(`  ⊘ 不可判：工程文件不存在（${PROJECT}）⇒ 本次没验，不能报绿`);
  console.error("     ⇒ 显式传一个存在的 .yanshi，或补上 exports/demo.yanshi");
  process.exit(3);
}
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
async function regionHash() {
  const d = await call("render_region", { region: [0, 0, 256, 256], include_image: true });
  return d.blob_hash;
}
const begin = await (await fetch(`${BASE}/api/documents/import?begin=1`, { method: "POST" })).json();
await fetch(`${BASE}/api/documents/import?upload=${begin.upload_id}&offset=0`, {
  method: "POST", headers: { "content-type": "application/octet-stream" },
  body: readFileSync(PROJECT),
});
const fin = await (await fetch(`${BASE}/api/documents/import?upload=${begin.upload_id}&finish=1`, { method: "POST" })).json();
doc = fin.doc_id; token = fin.token;
const st = await call("get_state", {});
const layers = st.layers || [];
const base = await regionHash();
await call("create_layer", { layer_id: "guard_probe" });
const afterCreate = await regionHash();
const a = check(afterCreate === base, "**白名单内（建空层）画面必须不变** ✓",
  afterCreate === base ? "blob 相同 ✓" : "blob 变了 ✗ —— 说明白名单判错了 ✗");
let hits = [];
for (const L of layers) {
  const lid = L.layer_id;
  await call("update_layer", { layer_id: lid, patch: { visible: false } });
  if ((await regionHash()) !== base) hits.push(lid);
  await call("update_layer", { layer_id: lid, patch: { visible: true } });
}
const b = check(hits.length >= 1, "**至少一层的可见性能改变画面** ✓",
  hits.length ? `${hits.length}/${layers.length} 层生效 ✓` : "0 层生效 ✗ —— 渲染侧没看 visible ✗");
console.log(`  结论：成对守卫 ${a && b ? "**成立 ✓**" : "**未成立 ✗**"}`);
process.exit(a && b ? 0 : 1);
