#!/usr/bin/env node
// 变异记录（恢复自 e7e20c389^，日记注释剥离时被删）：
// 这样"变异后仍绿"就可能是**没读到我变异的那个文件**，而不是判据真的能红。

import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { trackTemp } from "./lib/temp-dirs.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCRIPT = join(REPO_ROOT, "scripts/package-release.sh");
const failures = [];
const TARGET = "x86_64-unknown-linux-musl";

let fn = "";
try {
  fn = execFileSync("sed", ["-n", "/^target_installed()/,/^}/p", SCRIPT], { encoding: "utf8" });
} catch (error) {
  failures.push(`从 ${SCRIPT} 提取 target_installed() 失败：${error}`);
}
if (!fn.includes("target_installed()")) failures.push("提取到的片段里没有 target_installed()");

const callWith = (home) => {
  const probe = join(home, "probe.sh");
  writeFileSync(probe, `${fn}\ntarget_installed "${TARGET}"\necho "RC=$?"\n`);
  const out = execFileSync("bash", [probe], { encoding: "utf8", env: { ...process.env, HOME: home } });
  const m = /RC=(\d+)/.exec(out);
  return m ? Number(m[1]) : null;
};

const root = trackTemp(mkdtempSync(join(tmpdir(), "yanshi_ti_")));
try {
  const a = join(root, "a");
  mkdirSync(join(a, ".rustup", "toolchains", "stable-x86_64-unknown-linux-gnu", "lib", "rustlib", TARGET), { recursive: true });
  const rcA = callWith(a);

  const b = join(root, "b");
  mkdirSync(join(b, ".rustup", "toolchains"), { recursive: true });
  const rcB = callWith(b);

  const c = join(root, "c");
  mkdirSync(c, { recursive: true });
  const rcC = callWith(c);

  console.log(`  · 三态读数：已安装=${rcA} 明确没装=${rcB} 无法判断=${rcC}`);
  if (rcA !== 0) failures.push(`目标目录存在时应当回 0（已安装），实得 ${rcA}`);
  if (rcB !== 1) failures.push(`有 rustup 但缺目标时应当回 1（明确没装），实得 ${rcB}`);
  if (rcC !== 2) failures.push(`没有 rustup 时应当回 2（**无法判断**，不能当成已安装），实得 ${rcC}`);
} finally {
  rmSync(root, { recursive: true, force: true });
}

if (failures.length) {
  console.log("  ✗ 三态判据未通过：");
  for (const f of failures) console.log(`    - ${f}`);
  process.exit(1);
}
console.log("  ✓ target_installed 三态分开（0/1/2）");
