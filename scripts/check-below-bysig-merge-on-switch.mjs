#!/usr/bin/env node
import { readFileSync } from "node:fs";

const path = "crates/yanshi-render/src/render_accumulation.rs";
const src = readFileSync(path, "utf8");

const checks = [
  {
    what: "① 切签名时从 `by_sig` 取回旧块（`c.by_sig.remove(&sig)`）",
    ok: /c\.by_sig\.remove\(&sig\)/.test(src),
  },
  {
    what: "② 取回之后强制写回（`needs_write` 里含 `merged_from_by_sig`）",
    ok: /let needs_write = merged_from_by_sig\s*\n?\s*\|\|/.test(src),
  },
];

for (const check of checks) console.log(`  ${check.ok ? "✓" : "✗"} ${check.what}`);
const missing = checks.filter((check) => !check.ok);
if (missing.length > 0) {
  console.error(
    `  ✗ ${missing.length} 处缺失 ⇒ 切回旧签名时会读到「by_sig 的旧子集」（外部审计 R-03）`,
  );
  process.exit(1);
}
console.log("✓ 切回旧签名会合并 `by_sig` 的旧块并写回（结构检查：只证明这两行代码在）");
