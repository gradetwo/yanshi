#!/usr/bin/env node
//
//
//
import { readFileSync } from "node:fs";

const src = readFileSync("crates/yanshi-render/src/render.rs", "utf8");
const at = src.indexOf('"BAND_START thread={:?} y={} rows={} t_ns={} region=({},{},{},{})');
if (at < 0) {
  console.error("  ⊘ 不可判：找不到 `BAND_START` 的格式串（探针改名了？）");
  process.exit(3);
}
// 取 format! 的实参段：从格式串之后到匹配的 `)` 结束（按括号配平）
const open = src.indexOf("(", src.indexOf("format!", at - 200));
let depth = 0;
let index = open;
let end = open;
while (index < src.length) {
  if (src[index] === "(") depth += 1;
  else if (src[index] === ")") {
    depth -= 1;
    if (depth === 0) {
      end = index;
      break;
    }
  }
  index += 1;
}
const body = src.slice(open, end);
// 去掉格式串本身与注释
const code = body
  .replace(/"(?:[^"\\]|\\.)*"/g, "")
  .split("\n")
  .map((line) => line.replace(/\/\/.*$/, ""))
  .join("\n");
//   我第一次就是这么错的：把时间戳当成了 `rx`，判据直接报"region 第 1 位不是 rx"）。
const args = code
  .split(",")
  .map((part) => part.trim())
  .filter((part) => part.length > 0 && part !== "(");

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label);
};

check(args.length === 8, "实参共 8 个（thread/y/rows/t_ns ＋ region 四个）", `实测 ${args.length}`);
check(/duration_since/.test(args[3] || ""), "第 4 个实参（`t_ns`）是时间戳", args[3]);
for (const [offset, name] of ["rx", "ry", "rw", "rh"].entries()) {
  const arg = args[4 + offset] || "";
  check(arg.includes(name), `第 ${5 + offset} 个实参（region 第 ${offset + 1} 位）是 \`${name}\``, arg);
}

if (failures.length) {
  console.error(`  ✗ ${failures.length} 项没成立 ⇒ 探针会把时间戳当坐标（外部审计 R-12）`);
  process.exit(1);
}
console.log("✓ BAND_START 的实参顺序与占位符一致（结构检查：只证明顺序）");
