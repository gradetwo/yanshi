#!/usr/bin/env node
//
//
//
import { readFileSync } from "node:fs";

const src = readFileSync("crates/yanshi-server/src/service.rs", "utf8");
const at = src.indexOf("let (replayed, unreplayable) = self.materialize_pending_replayable_blobs");
if (at < 0) {
  console.error("  ⊘ 不可判：找不到 `materialize_pending_replayable_blobs` 的调用点（改名了？）");
  process.exit(3);
}
const window = src.slice(at, at + 800);
const condition = /if\s+([^{]+)\{/.exec(window.replace(/^\s*let[^;]+;\s*/, ""));
const text = condition ? condition[1] : "";
const mentionsBoth = text.includes("replayed") && text.includes("unreplayable");
console.log(
  `  ${mentionsBoth ? "✓" : "✗"} 记账条件同时覆盖 replayed 与 unreplayable：${text.trim() || "（没解析到）"}`,
);
if (!mentionsBoth) {
  console.error(
    "  ✗ 条件只看 `replayed` ⇒ 「一个都没补回来」时不可重放的计数不会写入文档状态（外部审计 S-03）",
  );
  process.exit(1);
}
console.log("✓ 全部重放失败时也会记账（结构检查：只证明这个条件在，不声称验证运行时）");
