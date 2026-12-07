#!/usr/bin/env node
//
//
//
// **用法**：`node scripts/tool-native-brush-determinism.mjs <base> <doc> <token>`
//

import { spawnSync } from "node:child_process";
import { statSync } from "node:fs";

const OUT = process.env.NATIVE_BRUSH_OUT || "/tmp/native_brush.bin";

function fail(message) {
  console.error("  ✗ " + message);
  console.error("结论：原生画笔字节判据不合格 ✗");
  process.exit(1);
}

const run = spawnSync(
  "cargo",
  ["test", "-p", "yanshi-wasm", "--test", "native_brush_bytes", "--", "--nocapture"],
  { encoding: "utf8", maxBuffer: 32 * 1024 * 1024, timeout: 90_000 },   // ★ 加超时（10 分钟 ✓）：spawnSync 同步 ⇒ 挂住会占住事件循环 ⇒ setTimeout 守卫烧不到 ✗
);

if (run.error) {
  console.error(
    "✗ 前置不成立：起不了 `cargo` ⇒ 判据无法运行（**不是通过** ✗）⇒ " + run.error.message +
    "（CI 的判据分片本来就要 `cargo build` ⇒ 那里应当有 cargo ✓）",
  );
  process.exit(3);   // ★ 判据跑不了 ⇒ 退 3（原退 2 ✗：那是"用法错"码 ✓）
}
const out = (run.stdout || "") + (run.stderr || "");

for (const line of out.split("\n")) {
  if (line.includes("NATIVE_BRUSH")) console.log("  " + line.trim());
}

if (run.status !== 0) {
  const tail = out.split("\n").filter((l) => l.trim()).slice(-20);
  console.error("  ✗ Rust 测试失败（退出码 " + run.status + "）⇒ 下面是它最后 20 行：");
  for (const line of tail) console.error("      " + line.slice(0, 160));
  fail("原生画笔字节测试没过");
}

if (!/NATIVE_BRUSH twice_same=true/.test(out)) {
  fail(
    "测试过了，但**没有**打出 `NATIVE_BRUSH twice_same=true` " +
    "⇒ 要么这次没跑到那一步、要么确定性断言被拿掉了 ⇒ 判据无法成立（不是通过）",
  );
}
let size = 0;
try {
  size = statSync(OUT).size;
} catch {
  fail(`测试过了，但产物 ${OUT} 不存在 ⇒ 它**什么都没写** ⇒ 判据无法成立（不是通过）`);
}
if (size === 0) fail(`产物 ${OUT} 是 0 字节 ⇒ 判据无法成立（不是通过）`);

console.log(`  产物：${OUT}（${size} 字节 ✓）`);
console.log("结论：✓ 原生画笔字节测试既跑到了、又自证了逐字节确定性 ✓");
process.exit(0);
