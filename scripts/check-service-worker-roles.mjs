#!/usr/bin/env node
//
//
//
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { STAMP_TOKEN } from "./pwa-stamp.mjs";

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

const EMBEDDED = "crates/yanshi-http/assets/service-worker.js";
const STATIC = "web/service-worker.js";

// **① 的口径（xiaomi 审计 H-2 补强）**：不只 `web/sw.js` 本名 ——
let swResidue = [];
try {
  swResidue = readdirSync("web").filter((n) => n === "sw.js" || n.startsWith("sw.js."));
} catch {
  console.error("  ⊘ 判据前提不成立：读不到 web/（不是产品问题）");
  process.exit(3);
}
check(swResidue.length === 0, "没有第二份静态 worker（`web/sw.js*` 全部不许存在）",
  swResidue.length ? `残留：${swResidue.join("、")}` : "");
if (!existsSync(EMBEDDED) || !existsSync(STATIC)) {
  console.error(`  ⊘ 不可判：${EMBEDDED} 或 ${STATIC} 不存在（静态那份由 pwa-sync-viewer.mjs 生成；不是产品问题）`);
  process.exit(3);
}
const embedded = readFileSync(EMBEDDED, "utf8");
const statik = readFileSync(STATIC, "utf8");
check(embedded.includes("__BUILD_ID__"), "内嵌那份保留 `__BUILD_ID__`（服务端请求时替换）", "丢了 ⇒ 缓存永不失效");
check(!statik.includes("__BUILD_ID__"), "静态托管那份已打上具体戳（不再有占位符）", "还有占位符 ⇒ 静态托管下缓存永不失效");
const stamp = statik.match(new RegExp(`yanshi-shell-${STAMP_TOKEN}`));
check(Boolean(stamp), "静态托管那份带 `yanshi-shell-<非占位戳>` 戳", stamp ? stamp[0] : "没找到");
for (const [name, text] of [["内嵌", embedded], ["静态托管", statik]]) {
  check(
    text.includes("/wasm/yanshi_wasm_bg.wasm"),
    `${name}那份预缓存内核 wasm`,
    "没有 ⇒ 离线打不开",
  );
}

if (failures.length) {
  console.error(`  ✗ ${failures.length} 项没成立（外部审计 S-10）`);
  process.exit(1);
}
console.log("✓ 只有一份 Service Worker，内嵌／静态托管两种角色各自正确");
