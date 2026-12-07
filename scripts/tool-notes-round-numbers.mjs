#!/usr/bin/env node
//
//
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const file = join(root, "docs/design/implementation-notes.md");
const text = readFileSync(file, "utf8");

const seen = new Map();
const dups = [];
for (const m of text.matchAll(/^## 第 (\d+) 轮/gm)) {
  const n = m[1];
  if (seen.has(n)) dups.push(n); else seen.set(n, true);
}

const total = seen.size + dups.length;
if (dups.length > 0) {
  console.error(`❌ 轮次编号重复 ⇒ 判据红：共 ${total} 条，重复编号 ${dups.length} 个`);
  for (const d of [...new Set(dups)].sort((a, b) => a - b)) console.error(`   第 ${d} 轮 出现多次`);
  console.error("   处理：给重复出现的那一条改成未使用的编号（保持追加语义，不改历史正文）。");
  process.exit(1);
}
console.log(`✓ 轮次编号唯一：共 ${total} 条，无重复 ✓`);
