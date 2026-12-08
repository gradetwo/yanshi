#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";

const base = process.argv[2];
const maxArg = process.argv.indexOf("--max");
const max = maxArg > 0 ? Number(process.argv[maxArg + 1]) : 10;
const dry = process.argv.includes("--dry");
if (!base) { console.error("用法: node scripts/generate-tool-examples.mjs <server-base> [--max N] [--dry]"); process.exit(2); }
const doc = "genex";
const created = await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 900, height: 640 }),
}).then((r) => r.json());
const token = created.token;
if (!token) { console.error("建文档没拿到 token ⇒ 判据无法运行（不是成功）"); process.exit(1); }
const call = (tool, args) =>
  fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }),
  }).then(async (r) => (r.ok ? r.json() : r.json().catch(() => ({ ok: false }))));

const catalogue = await call("__nope__", {}).then(() => null).catch(() => null);
const all = await fetch(`${base}/api/tools?doc=${doc}&token=${token}`).then((r) => r.json());
const tools = new Map((all.tools || []).map((tool) => [tool.name, tool]));

const path = "crates/yanshi-server/src/tools_examples.rs";
const source = readFileSync(path, "utf8");
const start = source.indexOf("pub const TOOL_EXAMPLES");
const end = source.indexOf("\n];", start);
if (start < 0 || end < start) {
  console.error("  ⊘ 找不到 `TOOL_EXAMPLES` 的起止边界 ⇒ **不写文件**（宁可不改，也不写坏源文件）");
  process.exit(3);
}
let block = source.slice(start, end);
const have = new Set(
  [...block.matchAll(/\("([^"]+)",\s*r#"/g)].map((match) => match[1]),
);
console.log(`  已有示例 ${have.size} 条；清单 ${tools.size} 个工具`);

await call("create_layer", { layer_id: "L1", name: "Layer 1" });
await call("brush_stroke", { layer_id: "L1", object_id: "o1", brush: "100%_Opaque", size: 40,
  points: [[60, 60, 1], [120, 60, 1]] });

const DESTRUCTIVE = ["delete", "remove", "clear", "reset", "drop"];
const EXCLUDE = new Map([
  ["begin_transaction", "与 begin_changeset 互斥：同一会话只能开一个变更集/事务"],
  ["commit_transaction", "同上：没有 begin_transaction 时它无从谈起"],
  ["abort_transaction", "同上"],
]);
const valueFor = (name, kind) => {
  const k = String(kind || "").toLowerCase();
  if (["layer_id", "layer"].includes(name)) return "L1";
  if (["doc_id", "document"].includes(name)) return "demo";
  if (name === "object_id") return "o1";
  if (["number", "integer"].includes(k)) return 1;
  if (k === "boolean") return true;
  if (k === "array") return [];
  if (k === "object") return {};
  return "x";
};
const candidates = [...tools.keys()].filter((n) => !have.has(n) && !have.has(n + ".myb")
  && !DESTRUCTIVE.some((d) => n.includes(d)) && !EXCLUDE.has(n)).sort();
for (const [name, why] of EXCLUDE) {
  if (!have.has(name) && tools.has(name)) console.log(`  （预先排除）${name}：${why}`);
}
let added = 0;
for (const name of candidates) {
  if (added >= max) break;
  const schema = tools.get(name).inputSchema || {};
  const props = schema.properties || {};
  const args = {};
  for (const key of schema.required || []) args[key] = valueFor(key, (props[key] || {}).type);
  const outcome = await call(name, args);
  if (outcome.ok) {
    if (block.includes('"' + name + '",')) {
      console.log(`  = ${name} 已有示例 ⇒ 跳过（不重复追加）`);
    } else {
    block = block.replace("&[\n", '&[\n    (\n        "' + name + '",\n        r#"' + JSON.stringify(args) + '"#,\n    ),\n');
    added += 1;
    }
    console.log(`  ✓ ${name} 跑通 ⇒ 收录 ${JSON.stringify(args).slice(0, 60)}`);
  } else {
    const detail = String((outcome.context || {}).detail || "");
    const needsPrior = /不存在|未找到|not found|no such|missing|不在日志|从未存在|找不到|没有可修改|已经有一个打开的|先 begin_|需要 delta 或 transform|缺少必填参数 path|order 必须是全部存活图层|需要 suggestion_id 或 patch|已经存在/i.test(detail);
    console.log(`  ${needsPrior ? "⊙" : "✗"} ${name} ${needsPrior ? "需要前置状态（不收录，但抄的人先备好就行）" : "示例被拒（不收录 ⇒ 抄走会失败）"}⇒ ${detail}`);
  }
}
if (!dry) writeFileSync(path, source.slice(0, start) + block + source.slice(end));
console.log(`  本轮新增 ${added} 条${dry ? "（--dry：没写文件）" : ""}`);
