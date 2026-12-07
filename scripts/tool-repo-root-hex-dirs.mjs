#!/usr/bin/env node
//
//
import { readdirSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bad = [];
for (const name of readdirSync(root)) {
  if (!/^[0-9a-f]{64}$/.test(name)) continue;
  try { if (statSync(join(root, name)).isDirectory()) bad.push(name); } catch (_) { /* 竞态：忽略 */ }
}
if (bad.length > 0) {
  console.error(`❌ 仓库根出现 64 位十六进制命名目录 ⇒ 判据红：${bad.length} 个`);
  for (const b of bad.slice(0, 5)) console.error(`   ${b}`);
  console.error("   处理：删掉它们；并检查是哪条判据把 token 当成了下载目录。");
  process.exit(1);
}
console.log("✓ 仓库根没有 64 位十六进制命名目录 ✓");
