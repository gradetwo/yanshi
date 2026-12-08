#!/usr/bin/env node
import { readFileSync } from "node:fs";

const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) failures.push(label + (detail ? `：${detail}` : ""));
};

let buf;
try {
  buf = readFileSync("web/index.html");
} catch {
  console.error("  ⊘ 判据前提不成立：读不到 web/index.html（不是产品问题）");
  process.exit(3);
}

const offset = buf.indexOf("<meta charset");
check(offset !== -1, "index.html 含 <meta charset 声明", offset === -1 ? "未找到" : `字节偏移 ${offset}`);
if (offset !== -1) {
  check(offset < 1024, "<meta charset> 落在前 1024 字节内", `偏移 ${offset} / 窗口 1024`);
}

if (failures.length) {
  console.error(`✗ check-charset-window：${failures.length} 条不过`);
  process.exit(1);
}
console.log("✓ check-charset-window");
