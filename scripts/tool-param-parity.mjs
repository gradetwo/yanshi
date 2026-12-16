#!/usr/bin/env node
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
const token = process.argv[3];
if (!base || !token) { console.error("用法: node scripts/tool-param-parity.mjs <server-base> <token>"); process.exit(2); }
const catalogue = await fetch(`${base}/api/tools`).then((r) => r.json());
const tools = catalogue.tools || catalogue.data?.tools || [];
if (!tools.length) { console.error("没取到工具清单 ✗"); process.exit(2); }
const doc = "tp1";
const created = await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 900, height: 640 }),
}).then((r) => r.json()).catch(() => ({}));
const probeToken = created.token || token;                 // 建不出来就退回调用方给的 ✓
if (created.token) console.log("  已为对账文档 " + doc + " 取到专用 token ✓");
else console.log("  ⚠ 未能为 " + doc + " 取到 token ⇒ 退回调用方那个（可能不匹配 ⇒ 会全判无效 ✗）");
let checked = 0, mismatched = 0, unchecked = 0;
const rows = [];
for (const tool of tools) {
  const name = tool.name;
  const declaredParams = Array.isArray(tool.parameters)
    ? tool.parameters
    : Object.entries(tool.inputSchema?.properties || {}).map(([name, schema]) => ({
        name,
        type: schema?.type,
        required: (tool.inputSchema?.required || []).includes(name),
        description: schema?.description,
      }));
  const declared = new Set(declaredParams.map((p) => p.name));
  const argumentsForProbe = { __probe_unknown__: 1 };
  const response = await fetch(`${base}/api/tools?doc=${doc}&token=${probeToken}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: name, arguments: argumentsForProbe }),
  }).then((r) => r.json());
  const detail = (response.context || {}).detail || "";
  const match = detail.match(/可用参数：(.+)$/);
  if (!match) { unchecked += 1; continue; }
  const parts = match[1].split(/[；;]\s*框架级参数[：:]/);
  const acceptedText = parts[0];
  const accepted = new Set(
    acceptedText.split(/[,，、]/).map((s) => s.trim())
      .filter((name) => name && name !== "无" && name !== "none"),
  );
  if (parts[1]) {
    const fwText = parts[1].replace(/[（(][^）)]*[）)]/g, "");
    for (const fw of fwText.split(/[,，、/]/).map((s) => s.trim()).filter(Boolean)) {
      accepted.add(fw);
    }
  }
  for (const fw of ["doc_id", "actor", "session"]) {
    if (declared.has(fw)) accepted.add(fw);
  }
  declared.delete("__probe_unknown__");
  const missing = [...accepted].filter((p) => !declared.has(p));       // 实现收、声明没有
  const extra = [...declared].filter((p) => !accepted.has(p));         // 声明有、实现不收
  checked += 1;
  if (missing.length || extra.length) {
    mismatched += 1;
    rows.push({ name, missing, extra });
  }
}
console.log(`  对账完成：可对账 ${checked} 个 ✓、未能对账 ${unchecked} 个（先报了别的错）、不一致 ${mismatched} 个`);
for (const row of rows.slice(0, 12)) {
  console.log(`  ${row.name.padEnd(24)} 实现收了但没声明: [${row.missing.join(", ")}]｜声明了但不收: [${row.extra.join(", ")}]`);
}
if (checked === 0) {
  console.log("结论：**一个都没能对账** ✗ ⇒ 判据无效（不是「全部一致」✗）");
  process.exit(1);
}
console.log(mismatched ? `结论：${mismatched} 个工具的声明与实现不一致 ✗` : "结论：全部一致 ✓");
process.exit(mismatched ? 1 : 0);
