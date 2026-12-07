#!/usr/bin/env node
// **内核的数学必须两端同源**（第 809 轮）：`crates/yanshi-render` 与 `crates/yanshi-core` 是
//
//
//
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

// ⚠️ **范围必须包含 wasm 门面层** ✗（第 821 轮实测 ✓）：原先只扫 render/core ✓ ⇒
const ROOTS = ["crates/yanshi-render/src", "crates/yanshi-core/src", "crates/yanshi-wasm/src"];
const FORBIDDEN = [
  "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh",
  "exp", "exp2", "ln", "log2", "log10", "powf", "powi", "hypot", "cbrt", "mul_add",
  "sin_cos", "exp_m1", "ln_1p", "asinh", "acosh", "atanh",
];
const forbiddenRe = new RegExp("\\.(" + FORBIDDEN.join("|") + ")\\s*\\(");

let files = 0;
let libmCalls = 0;
let sqrtCalls = 0;
const offences = [];

for (const root of ROOTS) {
  let entries;
  try {
    entries = readdirSync(root, { withFileTypes: true });
  } catch {
    console.error(`❌ 扫不到目录 ${root} ⇒ 判据无法运行（不是通过 ✗）`);
    process.exit(1);
  }
  for (const entry of entries) {
    if (!entry.isFile() || !entry.name.endsWith(".rs")) continue;
    files += 1;
    const path = join(root, entry.name);
    readFileSync(path, "utf8").split("\n").forEach((text, index) => {
      const trimmed = text.trim();
      if (trimmed.startsWith("//")) return; // 注释里提到函数名不算违规 ✓
      libmCalls += (text.match(/libm::/g) || []).length;
      sqrtCalls += (text.match(/\.sqrt\s*\(/g) || []).length;
      const m = text.match(forbiddenRe);
      if (m) offences.push({ path, line: index + 1, call: m[0], text: trimmed });
    });
  }
}

if (files === 0) {
  console.error("❌ 一个 .rs 也没扫到 ⇒ 判据变成空话（不是通过 ✗）");
  process.exit(1);
}

console.log(`  扫描：${ROOTS.join(" + ")} ⇒ ${files} 个文件`);
console.log(`  同源数学调用：libm:: ${libmCalls} 处 ✓｜允许的 .sqrt( ${sqrtCalls} 处 ✓（IEEE 要求正确舍入 ✓）`);

if (offences.length > 0) {
  console.error(`  ✗ 内核里出现了 ${offences.length} 处"各平台各自实现"的浮点调用 ⇒ 两种渲染模式可能给出不同画面：`);
  for (const o of offences.slice(0, 12)) {
    console.error(`     - ${o.path}:${o.line} ⇒ ${o.call}｜${o.text.slice(0, 70)}`);
  }
  console.error("  ⇒ 修法：换成 `libm::…`（纯 Rust ✓ ⇒ 同一份源码编两次 ⇒ 逐位相同 ✓）；");
  console.error("     `.powi(2)` 这类**能消掉的**就直接写成乘法 ✓（乘法是 IEEE 精确规定的 ✓）。");
  process.exit(1);
}
console.log("  ✓ 内核里的数学全部同源（或属于 IEEE 要求精确的那些运算）⇒ 两端结果逐位相同由构造保证");
