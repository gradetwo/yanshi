#!/usr/bin/env node
//
//
import { readdirSync } from "node:fs";
import { execFileSync } from "node:child_process";

const dir = "scripts";
const files = readdirSync(dir).filter((f) => f.endsWith(".mjs")).sort();
const bad = [];
for (const f of files) {
  try {
    execFileSync(process.execPath, ["--check", `${dir}/${f}`], { stdio: "pipe", timeout: 90_000 });
  } catch (error) {
    const out = String((error && error.stderr) || (error && error.message) || error);
    bad.push({ file: f, first: out.split("\n").slice(0, 3).join(" | ").slice(0, 200) });
  }
}
if (bad.length) {
  console.error("❌ 有 " + bad.length + " 个 scripts/*.mjs 语法不过（cargo 的三种门禁都不查 JS ✗）：");
  for (const b of bad) console.error("   - " + b.file + " ⇒ " + b.first);
  process.exit(1);
}
console.log("✓ " + files.length + " 个 scripts/*.mjs 全部通过 node --check");
