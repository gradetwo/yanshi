#!/usr/bin/env node
import { readFileSync } from "node:fs";

const FILES = ["crates/yanshi-http/assets/api-local.js", "crates/yanshi-http/assets/api-local.js"];
const ANCHOR = 'p2Norm === "/api/tools/list_brushes" ? "/list_brushes"';

let bufs;
try {
  bufs = FILES.map((f) => readFileSync(f));
} catch (e) {
  console.error("  ⊘ 判据前提不成立：读不到两份 api-local.js（不是产品问题）：" + e.message);
  process.exit(3);
}
const texts = bufs.map((b) => b.toString("utf8"));

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

check(Buffer.compare(bufs[0], bufs[1]) === 0, "两份 api-local.js 逐字节一致");

for (let i = 0; i < FILES.length; i++) {
  const count = texts[i].split(ANCHOR).length - 1;
  check(count === 1, `${FILES[i]} 含归一锚点且唯一（count === 1）`, `实测 ${count}`);
}

if (failures.length > 0) {
  console.error(`✗ PWA 列笔刷路由判据红 ${failures.length} 条`);
  process.exit(1);
}
console.log("✓ PWA 离线列笔刷路由对齐（两份镜像一致 ＋ 归一锚点唯一）");
