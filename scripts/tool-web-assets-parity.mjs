#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **∴ 变异点 ✗**：**改源头的一个可同步文件**✗ ⇒ **∴ 判据必红** ✓
// 用法：node scripts/tool-web-assets-parity.mjs

import { readFileSync, existsSync, statSync } from "node:fs";
import { join } from "node:path";

const SRC = "crates/yanshi-http/assets";
const DST = "web";
const FILES = ["viewer-app.js", "viewer.css", "i18n.js", "mp4-lite.js", "webm-lite.js", "timelapse-local.js", "service-worker.js", "api-local.js", "store.js"];

let failed = 0;
console.log("  ── 源头 vs web（逐字节）──");
for (const f of FILES) {
  const a = join(SRC, f);
  const b = join(DST, f);
  if (!existsSync(a)) { console.log(`    ⚠ ${f}：源头没有（跳过）`); continue; }
  if (!existsSync(b)) { console.log(`    ✗ ${f}：web 侧缺失`); failed += 1; continue; }
  const rawA = readFileSync(a);
  const rawB = readFileSync(b);
  const stampRe = /yanshi-shell-(?:__BUILD_ID__|[0-9]+)/g;
  const normA = rawA.toString("utf8").replace(stampRe, "yanshi-shell-STAMP");
  const normB = rawB.toString("utf8").replace(stampRe, "yanshi-shell-STAMP");
  const sameRaw = rawA.equals(rawB);
  const same = sameRaw || normA === normB;
  const note = sameRaw ? "" : same ? "（**仅缓存戳不同 ✓**）" : "";
  if (!same) failed += 1;
  console.log(`    ${same ? "✓" : "✗"} ${f}（源头 ${statSync(a).size} B｜web ${statSync(b).size} B）${note}`);
}
console.log("");
if (failed === 0) {
  console.log("  结论：✓ 所有可同步的前端文件两边逐字节一致");
  process.exit(0);
}
console.error(`  结论：✗ ${failed} 个文件不一致 ⇒ **∴ 改源头后**必须**跑 npm run pwa:sync** ✓`);
process.exit(1);
