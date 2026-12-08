#!/usr/bin/env node
import { execFileSync } from "node:child_process";

const CEILING = 990_000;

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

let size;
try {
  size = execFileSync("git", ["show", "HEAD:web/index.html"], { maxBuffer: 32 * 1024 * 1024 }).length;
} catch {
  console.error("  ⊘ 判据前提不成立：git show HEAD:web/index.html 取不到（不在 git 仓库？不是产品问题）");
  process.exit(3);
}

const ratio = size / CEILING;
check(ratio <= 1, `index.html ${size.toLocaleString("en")} 字节 ≤ 预算 ${CEILING.toLocaleString("en")}`,
  ratio > 1 ? `超出 ${(size - CEILING).toLocaleString("en")} 字节 ⇒ 要么瘦身，要么带着理由抬棘轮` : `用了 ${(ratio * 100).toFixed(1)}%`);
if (ratio <= 1 && ratio >= 0.95) {
  console.log(`  ⚠ 已用 ${(ratio * 100).toFixed(1)}% 预算 ⇒ 下次合并前先考虑瘦身（NEW-H1）`);
}

if (failures.length > 0) {
  console.error(`✗ 字节预算判据红 ${failures.length} 条`);
  process.exit(1);
}
console.log("✓ web/index.html 在字节预算内");
