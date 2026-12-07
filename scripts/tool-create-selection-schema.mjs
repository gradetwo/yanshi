#!/usr/bin/env node
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-create-selection-schema.mjs <base-url>"); process.exit(2); }
const docId = `sel-${process.pid}-${Date.now() % 100000}`;
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: docId, width: 400, height: 400 }),
})).json();
const token = created.token;
if (!token) { console.error("判据自身前提不成立：拿不到 token（不是产品问题）"); process.exit(3); }
const call = async (tool, args) => {
  const res = await fetch(`${base}/api/tools?doc=${docId}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }),
  });
  let body = {};
  try { body = await res.json(); } catch { /* 非 JSON */ }
  return { status: res.status, body };
};

const { execFileSync } = await import("node:child_process");
let build = "unknown";
try {
  build = execFileSync(process.env.YANSHI_SERVE_BIN || "target/release/yanshi-serve", ["--version"], {
    encoding: "utf8", timeout: 10000,
  }).trim();
} catch { /* 拿不到就报 unknown，不假装 */ }
console.log(`  build ⇒ ${build}`);

const pts = [[50, 50], [200, 50], [200, 200]];
const failures = [];

const ok = await call("create_selection", { selection_id: "sOk", shape: { kind: "polygon", points: pts } });
const listed = (await call("list_selections", {})).body?.selections ?? [];
const ids = listed.map((s) => s.selection_id);
console.log(`  shape.kind ⇒ status=${ok.status}｜ok=${ok.body?.ok}｜list=${JSON.stringify(ids)}`);
if (ok.body?.ok !== true) failures.push(`shape.kind 该成功（实测 status=${ok.status}）✗`);
if (!ids.includes("sOk")) failures.push("shape.kind 说成功了但 list_selections 里没有 ⇒ 静默无效 ✗");

for (const [name, args] of [
  ["顶层 kind", { selection_id: "sKind", kind: "polygon", points: pts }],
  ["顶层 type", { selection_id: "sType", type: "polygon", points: pts }],
  ["嵌套两层", { selection_id: "sNest", shape: { shape: { kind: "polygon", points: pts } } }],
]) {
  const got = await call("create_selection", args);
  const isError = got.status >= 400 || got.body?.ok === false;
  const after = (await call("list_selections", {})).body?.selections ?? [];
  const leaked = after.some((s) => s.selection_id === args.selection_id);
  console.log(`  ${name} ⇒ status=${got.status}｜ok=${got.body?.ok}｜建上了=${leaked}`);
  if (!isError) failures.push(`${name} 既没报错 ⇒ 静默接受 ✗（§96 那一类）`);
  if (leaked) failures.push(`${name} 报错了却仍然建上了选区 ⇒ 状态与错误不一致 ✗`);
}

if (failures.length) { console.log("  ✗ " + failures.join("；")); process.exit(1); }
console.log("  ✓ 只有 shape.kind 成功且真的建成；另三种写法都报错、都没建上");
