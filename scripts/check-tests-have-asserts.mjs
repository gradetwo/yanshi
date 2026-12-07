#!/usr/bin/env node
//
//
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const files = [];
for (const crate of readdirSync("crates")) {
  const dir = join("crates", crate, "tests");
  let entries;
  try {
    entries = readdirSync(dir);
  } catch {
    continue;
  }
  for (const entry of entries) {
    if (entry.endsWith(".rs")) files.push(join(dir, entry));
  }
}

const MEASUREMENT = /(bench|probe|sweep)/;

function hasAssertionInCode(text) {
  const stripped = text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
  return /assert!|assert_eq!|assert_ne!|panic!/.test(stripped);
}

const offenders = [];
let claiming = 0;
for (const file of files) {
  if (MEASUREMENT.test(file)) continue;
  const text = readFileSync(file, "utf8");
  if (!text.includes("判据")) continue;
  claiming += 1;
  const has_assert = hasAssertionInCode(text);
  if (!has_assert) offenders.push(file);
}

console.log(`  扫描 ${files.length} 个测试文件，其中**声称有判据**的 ${claiming} 个`);
for (const file of offenders) console.log(`  ✗ ${file} 提到「判据」但**没有任何断言**`);
if (offenders.length > 0) {
  console.error(`  ✗ ${offenders.length} 个测试文件的「判据」只写在注释里`);
  process.exit(1);
}
console.log("✓ 每个声称有判据的测试文件都**在代码里**（不是注释里）至少有一条断言");
if (process.argv.includes("--self-test")) {
  const cases = [
    ["代码里有断言", "fn t() { assert!(x, \"y\"); }", true],
    ["断言只在注释里", "// assert!(x);\n/// assert!(y);\nfn t() {}", false],
    ["完全没有", "fn t() {}", false],
  ];
  let pass = 0;
  for (const [label, text, want] of cases) {
    const got = hasAssertionInCode(text);
    const okCase = got === want;
    console.log(`  ${okCase ? "✓" : "✗"} ${label}：expected ${want} got ${got}`);
    if (okCase) pass += 1;
  }
  console.log(`自测：${pass}/${cases.length} 通过`);
  process.exit(pass === cases.length ? 0 : 1);
}

