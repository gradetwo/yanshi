#!/usr/bin/env node
//
//
import { readFileSync, readdirSync } from "node:fs";

// **★ 扫全部 `tools*.rs`** ✓（第 1274 轮）：Phase 2 把 `ALL_TOOLS`（工具声明）搬到了
const TOOLS_DIR = new URL("../crates/yanshi-server/src/", import.meta.url);
const src = readdirSync(TOOLS_DIR)
  .filter((name) => /^tools.*\.rs$/.test(name))
  .sort()
  .map((name) => readFileSync(new URL(name, TOOLS_DIR), "utf8"))
  .join("\n");
if (src.length < 1000) {
  console.error("  ⊘ 不可判：tools*.rs 拼起来不到 1000 字节（枚举或读取坏了）");
  process.exit(3);
}
const lines = src.split("\n");

const start = lines.findIndex((l) => l.includes('name: "liquify_push"'));
if (start < 0) { console.log("  ✗ 源码里找不到 name: \"liquify_push\""); process.exit(1); }

let sizeLine = null;
for (let i = start; i < Math.min(start + 200, lines.length); i += 1) {
  if (lines[i].includes('param!("size"')) { sizeLine = lines[i]; break; }
  if (i > start && lines[i].includes('name: "')) break;   // 已经走到下一个工具了
}
if (!sizeLine) {
  console.log("  ✗ liquify_push 的块里找不到 param!(\"size\")  ⇒ 判据跑不了（不是产品问题）");
  process.exit(3);
}
console.log(`  找到 size 的说明 ✓：${sizeLine.trim().slice(0, 120)}`);

const hasDiameter = /直径/.test(sizeLine);
const hasRadius = /radius/i.test(sizeLine);
console.log(`  ${hasDiameter ? "✓" : "✗"} 含「直径」（否则读者会当成半径）`);
console.log(`  ${hasRadius ? "✓" : "✗"} 含「radius」（否则读者不知道这个名字不存在／要 ×2）`);
if (!hasDiameter || !hasRadius) {
  console.log("  ✗ liquify_push 的 size 说明没有说清「直径 vs 半径」——这正是那个 2 倍静默错的入口");
  process.exit(1);
}
console.log("  ✓ liquify_push 的 size 说明同时说清了直径与 radius");
