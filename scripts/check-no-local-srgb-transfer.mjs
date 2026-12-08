#!/usr/bin/env node
import { readFileSync, readdirSync } from "node:fs";

const fails = [];
const check = (ok, msg) => { if (!ok) fails.push(msg); console.log(`  ${ok ? "✓" : "✗"} ${msg}`); };

const TOOLS_DIR = "crates/yanshi-server/src";
const FILES = readdirSync(TOOLS_DIR)
  .filter((name) => /^tools.*\.rs$/.test(name))
  .sort()
  .map((name) => `${TOOLS_DIR}/${name}`);
if (FILES.length < 1) {
  console.error("  ⊘ 不可判：一个 tools*.rs 都没找到（路径或枚举坏了）");
  process.exit(3);
}
const strip = (text) =>
  text
    .split("\n")
    .map((line) => {
      const i = line.indexOf("//");
      return i >= 0 ? line.slice(0, i) : line;
    })
    .join("\n");

for (const file of FILES) {
  let src = "";
  try {
    src = strip(readFileSync(file, "utf8"));
  } catch {
    console.error(`  ⊘ 不可判：读不到 ${file}`);
    process.exit(3);
  }
  const defs = [...src.matchAll(/fn\s+(srgb_to_linear|linear_to_srgb)\s*\(/g)].map((m) => m[1]);
  check(
    defs.length === 0,
    `① ${file} 里不许本地定义 sRGB 传递函数（实测 ${defs.length} 处${defs.length ? `：${defs.join(", ")}` : ""}）`,
  );
}

const tools = FILES.map((f) => strip(readFileSync(f, "utf8"))).join("\n");
const hasUse = /use\s+yanshi_render::color::\{[^}]*\b(srgb_to_linear|linear_to_srgb)\b[^}]*\}/.test(tools);
const hasPrefixed = /yanshi_render::color::(srgb_to_linear|linear_to_srgb)\s*\(/.test(tools);
check(
  hasUse || hasPrefixed,
  `② 服务端必须通过 yanshi_render::color 取这两个函数（use 或带前缀调用）`,
);

if (fails.length) {
  console.log(`\n  ✗ ${fails.length} 处不符（sRGB 传递函数必须只有一份）`);
  process.exit(1);
}
console.log("\n  ✓ 服务端不再自带 sRGB 传递函数，统一走 yanshi_render::color");
