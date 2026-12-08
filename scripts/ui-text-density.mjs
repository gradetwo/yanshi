#!/usr/bin/env node
import { readFileSync } from "node:fs";
const source = readFileSync("crates/yanshi-http/src/viewer.rs", "utf8")
  .split("\n")
  .map((line) => (/^\s*\/\//.test(line) ? "" : line))
  .join("\n");
const scriptRanges = [];
for (const match of source.matchAll(/<script[^>]*>([\s\S]*?)<\/script>/g)) {
  scriptRanges.push([match.index, match.index + match[0].length]);
}
const inScript = (index) => scriptRanges.some(([from, to]) => index >= from && index < to);
const offenders = [];
const lines = source.split("\n");
for (const match of source.matchAll(/>([^<>{}]{24,})</g)) {
  const text = match[1].trim();
  const cjk = (text.match(/[\u4e00-\u9fff]/g) || []).length;
  if (cjk < 24) continue;
  if (!/[；（]/.test(text)) continue;
  if (inScript(match.index)) continue;
  const line = source.slice(0, match.index).split("\n").length;
  offenders.push({ line, text });
}
if (offenders.length) {
  console.log("  ✗ 人类界面上还有 " + offenders.length + " 处大段解释（应进 title= 或只在 MCP 侧说清）：");
  for (const item of offenders.slice(0, 8)) {
    console.log("     - viewer.rs:" + item.line + "  " + item.text.slice(0, 56));
  }
  console.log("  结论：界面文字密度不合格 ✗");
  process.exit(1);
}
console.log("  ✓ 人类界面没有大段解释句（长说明都在 title= / 工具描述里）");
process.exit(0);
