#!/usr/bin/env node
// **部署脚本不许再用 `npx --yes` 现取工具**（上轮 E-12 ／ 05 复审 L-4 ✓）
//
//
//
import { readdirSync, readFileSync } from "node:fs";

const offenders = [];
let scanned = 0;
for (const f of readdirSync("scripts").sort()) {
  if (!/\.(sh|mjs|js|bash)$/.test(f)) continue;
  scanned++;
  const text = readFileSync(`scripts/${f}`, "utf8");
  text.split("\n").forEach((line, i) => {
    if (/^\s*#/.test(line)) return;            // 注释行不算 ✗→✓
    if (/^\s*\/\//.test(line)) return;          // JS 单行注释也不算
    if (line.includes("npx " + "--yes")) offenders.push(`${f}:${i + 1}`);  // **拆成两段**：否则本判据会**抓到自己的这一行**（第 301 轮「检查对象里不得有该检查本身的文字」✓）
  });
}
if (offenders.length) {
  console.log(`  ✗ ${offenders.length} 处活代码用 ${"npx " + "--yes"} 现取工具：${offenders.join("、")}`);
  process.exit(1);
}
console.log(`✓ deploy-tool-pin：扫了 ${scanned} 个脚本，活代码里没有 ${"npx " + "--yes"}（版本随 lockfile ✓）`);
