#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { parseToolRegistry } from "./lib/tool-registry.mjs";

const src = readFileSync(new URL("../crates/yanshi-server/src/tools_registry.rs", import.meta.url), "utf8");
if (src.length < 1000) {
  console.error("  ⊘ 不可判：tools_registry.rs 不到 1000 字节（读取坏了）");
  process.exit(3);
}

const entry = parseToolRegistry(src).find((t) => t.name === "liquify_push");
if (!entry) { console.log('  ✗ 注册表里找不到 liquify_push'); process.exit(1); }
if (!entry.paramsExpr || !entry.paramsExpr.startsWith("[")) {
  console.log("  ✗ liquify_push 的参数表不是内联 &[param!(...)] ⇒ 判据跑不了（不是产品问题）");
  process.exit(3);
}

const sizeLine = entry.paramsExpr.split("\n").find((l) => l.includes('param!("size"'));
if (!sizeLine) {
  console.log('  ✗ liquify_push 的块里找不到 param!("size")  ⇒ 判据跑不了（不是产品问题）');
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
