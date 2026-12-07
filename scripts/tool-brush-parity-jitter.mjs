#!/usr/bin/env node
//
//
//
//
//
//
// 用法：node scripts/tool-brush-parity-jitter.mjs <base-url> <doc> <token>

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";

const base = process.argv[2];
const doc = process.argv[3];
const token = process.argv[4];
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-brush-parity-jitter.mjs <base-url> <doc> <token>");
  process.exit(2);
}

const pkg = "crates/yanshi-wasm/pkg/yanshi_wasm.js";
if (!existsSync(pkg)) {
  console.error(
    `  ⊘ 不可判：找不到 ${pkg}（先 \`cargo build -p yanshi-wasm --target wasm32-unknown-unknown --release\` ＋ \`wasm-bindgen\`，或 \`make wasm\`）`,
  );
  process.exit(3);
}

/// 这 5 支：带随机、曾被 `dx`/`dy` 分歧毁掉、现已全部逐字节相同 ✓（见文件头 ✓）。
const BRUSHES = [
  "8B_Pencil#1",
  "Fountain_SF#1",
  "Fount-offset#1",
  "marker_fat",
  "marker_small",
];

const child = spawnSync(
  process.execPath,
  ["scripts/kernel-brush-parity.mjs", base, doc, token, pkg, ...BRUSHES],
  { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 90_000 },   // ★ 加超时（10 分钟 ✓）：spawnSync 是**同步**的 ⇒ 子进程挂住会**占住事件循环** ⇒ 上面的 setTimeout 守卫**烧不到** ✗ ⇒ 分片会永久挂住 ✓
);

const out = (child.stdout || "") + (child.stderr || "");
if (child.error) {
  console.error("❌ 判据自身的求值失败（不是产品问题）⇒ 子判据起不来或超时 ⇒ " + child.error.message + " ⇒ 退出码 3");
  process.exit(3);   // ★ 判据跑不了 ⇒ 退 3（原退 2 ✗：那是"用法错"码 ✓）
}
for (const line of out.split("\n")) {
  if (/^\s{2}\S+\/(red|grey|blue|white|black)\b/.test(line)) {
    console.log("  " + line.trim());
  }
}
if (child.status === 3) {
  console.error("  ⊘ 不可判：子判据报了「前提不成立」（退出码 3）⇒ 不是笔刷差异，是前提没成立");
  process.exit(3);
}
const conclusion = out.split("\n").filter((line) => line.includes("结论")).pop();
if (!conclusion) {
  console.error(
    "  ⊘ 不可判：子判据没打结论行（退出码 " + child.status + "）⇒ 判据无法运行，不是笔刷差异",
  );
  console.error(out.split("\n").slice(-8).join("\n"));
  process.exit(3);
}
console.log("  子判据结论：" + conclusion.trim());

if (child.status !== 0) {
  console.error(
    `结论：带随机的笔刷没有逐字节相同 ✗（子判据退出码 ${child.status}）` +
    "⇒ 两端在落笔链上又不一致了（`dx`/`dy` 对齐被撤销？）",
  );
  process.exit(1);
}
console.log(`结论：✓ 这 ${BRUSHES.length} 支带随机的笔刷在两种渲染模式下逐字节相同`);
process.exit(0);
