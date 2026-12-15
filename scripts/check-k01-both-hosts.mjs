#!/usr/bin/env node
import { readFileSync } from "node:fs";

const fails = [];
const check = (ok, msg) => { if (!ok) fails.push(msg); console.log(`  ${ok ? "✓" : "✗"} ${msg}`); };

const SHARED = "yanshi_core::stroke_length::total_length";

let server = "";
try {
  server = readFileSync("crates/yanshi-server/src/tools_brush_engine.rs", "utf8");
} catch {
  console.error("  ⊘ 不可判：读不到 crates/yanshi-server/src/tools.rs");
  process.exit(3);
}
const primeStart = server.indexOf("fn prime_stroke_total_length");
if (primeStart < 0) {
  console.error("  ⊘ 不可判：tools.rs 里找不到 prime_stroke_total_length");
  process.exit(3);
}
const primeBody = server.slice(primeStart, primeStart + 1200);
check(primeBody.includes(SHARED), `① 服务端的 prime_stroke_total_length 必须调 ${SHARED}`);

let wasm = "";
try {
  wasm = readFileSync("crates/yanshi-wasm/src/brush.rs", "utf8");
} catch {
  console.error("  ⊘ 不可判：读不到 crates/yanshi-wasm/src/brush.rs");
  process.exit(3);
}
const stampStart = wasm.indexOf("pub(crate) fn stamp(");
if (stampStart < 0) {
  console.error("  ⊘ 不可判：brush.rs 里找不到 stamp");
  process.exit(3);
}
const stripComments = (text) =>
  text
    .split("\n")
    .map((line) => {
      const i = line.indexOf("//");
      return i >= 0 ? line.slice(0, i) : line;
    })
    .join("\n");
const stampBody = stripComments(wasm.slice(stampStart, stampStart + 3000));
check(
  /state\.stroke_total_length\s*=/.test(stampBody),
  `② wasm 的 stamp 里必须有 state.stroke_total_length 赋值（否则压力曲线失效）`,
);

check(stampBody.includes(SHARED), `③ wasm 的赋值也必须来自 ${SHARED}（不许各写一份）`);

if (fails.length) {
  console.log(`\n  ✗ ${fails.length} 处不符（K-01：两宿主的总弧长）`);
  process.exit(1);
}
console.log("\n  ✓ 两个宿主都算 stroke_total_length，且调同一个共享函数");
