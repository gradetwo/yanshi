#!/usr/bin/env node
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const roots = ["crates"];
const files = [];
for (const root of roots) {
  for (const crate of readdirSync(root)) {
    const dir = join(root, crate, "tests");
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
}

function classifyCleanup(text, commonGuard = false) {
  const usesCommonGuard = /\bDirCleanup\s*\(/.test(text);
  const guarded = text.includes("struct Cleanup") || /impl Drop for \w+/.test(text)
    || (commonGuard && usesCommonGuard);
  const bound = /[\w_]+\s*=\s*(?:Temp)?Cleanup\s*\(/.test(text)
    || /[\w_]+\s*=\s*(?:common::)?DirCleanup\s*\(/.test(text)
    || /fn\s+\w*temp_dir\w*\s*\([^)]*\)\s*->\s*(?:Temp)\w+/.test(text)
    || /->\s*\([^)]*\bDirCleanup\b[^)]*\)/.test(text);
  return { guarded, bound };
}

const offenders = [];
for (const file of files) {
  const text = readFileSync(file, "utf8");
  if (!text.includes("std::env::temp_dir()")) continue;
  let commonGuard = false;
  try {
    commonGuard = /impl Drop for DirCleanup/.test(
      readFileSync(join(file, "..", "common", "mod.rs"), "utf8"),
    );
  } catch { commonGuard = false; }
  const { guarded, bound } = classifyCleanup(text, commonGuard);
  if (!guarded) { offenders.push(`${file}（没有 Drop 清理器）`); continue; }
  if (!bound) offenders.push(`${file}（有 Drop 类型但**从未绑定**）`);
}

console.log(`  扫描 ${files.length} 个测试文件，其中用 \`temp_dir()\` 的 ${files.length - offenders.length} 个有清理器`);
for (const file of offenders) console.log(`  ✗ ${file} 用了 \`temp_dir()\` 但没有 Drop 清理器`);
if (offenders.length > 0) {
  console.error(
    `  ✗ ${offenders.length} 个测试会把临时目录留在 /tmp（那是 1.9 GB 的 tmpfs ⇒ 会写满）`,
  );
  process.exit(1);
}
console.log("✓ 每个用 `temp_dir()` 的测试都带了 Drop 清理器，**且守卫真的被绑定**（两种形态：调用点绑定／助手返回守卫）");
if (process.argv.includes("--self-test")) {
  const cases = [
    ["只声明不绑定", "struct Cleanup(std::path::PathBuf);\nimpl Drop for Cleanup { fn drop(&mut self) {} }", true, false],
    ["调用点绑定", "struct Cleanup(PathBuf);\nimpl Drop for Cleanup { fn drop(&mut self) {} }\nlet _g = Cleanup(root.clone());", true, true],
    ["助手返回守卫", "struct TempRoot(PathBuf);\nimpl Drop for TempRoot { fn drop(&mut self) {} }\nfn temp_dir(n: &str) -> TempRoot { TempRoot(p) }", true, true],
    ["两样都没有", "std::env::temp_dir()", false, false],
    ["common 守卫绑定", "let _g = common::DirCleanup(root.clone());", true, true, true],
    ["common 守卫未证实 Drop", "let _g = common::DirCleanup(root.clone());", false, true, false],
    ["common 守卫只声明不绑定", "fn f() -> common::DirCleanup { todo!() }", false, false, true],
  ];
  let pass = 0;
  for (const [label, text, wantGuarded, wantBound, commonGuard] of cases) {
    const got = classifyCleanup(text, commonGuard);
    const okCase = got.guarded === wantGuarded && got.bound === wantBound;
    console.log(`  ${okCase ? "✓" : "✗"} ${label}：guarded=${got.guarded} bound=${got.bound}`);
    if (okCase) pass += 1;
  }
  console.log(`自测：${pass}/${cases.length} 通过`);
  process.exit(pass === cases.length ? 0 : 1);
}

