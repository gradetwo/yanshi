#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **∴ 变异（**两条 ✓）★**：
//   **∴ 甲**：**删掉 `new` 里的守卫** ⇒ **∴ ② 必红** ✓
//   **∴ 乙**：**把 `supports_sync_init` 移进 `impl`** ⇒ **∴ ① 必红** ✓
import { readFileSync } from "node:fs";

const SRC = "crates/yanshi-gpu/src/lib.rs";
const source = readFileSync(SRC, "utf8");

let failed = 0;
const check = (ok, name, detail) => {
  if (ok) {
    console.log(`  ✓ ${name}（${detail}）`);
  } else {
    console.error(`  ✗ ${name}（${detail}）`);
    failed += 1;
  }
};

const defIdx = source.indexOf("pub const fn supports_sync_init() -> bool {");
const implIdx = source.indexOf("impl Quantizer {");
check(
  defIdx !== -1 && implIdx !== -1 && defIdx < implIdx,
  "`supports_sync_init` 必须定义在**模块作用域**（**`impl Quantizer` 之前** ✓）",
  defIdx === -1 ? "找不到定义" : `定义在 ${defIdx}｜impl 在 ${implIdx}`
);

const newIdx = source.indexOf("pub fn new(lut: &[f32]) -> Result<Self, String> {");
const body = newIdx === -1 ? "" : source.slice(newIdx, newIdx + 700);
check(
  /if\s*!\s*supports_sync_init\(\)\s*\{\s*return\s+Err\(/.test(body),
  "`Quantizer::new` 必须在**开头**就守住平台（**`if !supports_sync_init() { return Err(…`** ✓）",
  newIdx === -1 ? "找不到 `new`" : "已检查函数体前 700 字节"
);

check(
  /wasm32|死锁/.test(body),
  "`Err` 文案必须**说明原因**（**含 `wasm32` 或 `死锁` 字样** ✓；**∴ 不许**只写一句「不支持」 ✓）",
  /wasm32/.test(body) ? "含 wasm32" : (/死锁/.test(body) ? "含 死锁" : "两者都没有")
);

console.log("");
if (failed === 0) {
  console.log("  结论：✓ 平台守卫在位（**wasm32 上明确报错 ⇒ 不死锁** ✓）");
  process.exit(0);
} else {
  console.error(`  结论：✗ 平台守卫缺失（${failed} 条）`);
  process.exit(1);
}
