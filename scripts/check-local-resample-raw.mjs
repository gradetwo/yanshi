#!/usr/bin/env node
//
//
//
import { readFileSync } from "node:fs";

const src = readFileSync("crates/yanshi-http/assets/api-local.js", "utf8");
const at = src.indexOf('if (path === "/api/tools/resample")');
const end = src.indexOf("// **P2c-59", at);
if (at < 0 || end < 0) {
  console.error("  ⊘ 不可判：找不到本地 `resample` 分支（函数改名了？）");
  process.exit(3);
}
const block = src
  .slice(at, end)
  .replace(/\/\*[\s\S]*?\*\//g, "")
  .replace(/^\s*\/\/.*$/gm, "");

const checks = [
  {
    what: "有 `image/x-yanshi-raw` 裸 RGBA 分支（在**比较**里，不只是注释）",
    ok: /===\s*"image\/x-yanshi-raw"/.test(block),
  },
  { what: "裸 RGBA 走 `ImageData`（不是 `createImageBitmap`）", ok: /g\.ImageData\(/.test(block) },
  {
    what: "不再把自家位图硬编码成 png",
    ok: !/createImageBitmap\(new Blob\(\[new Uint8Array\(blobBytes\)\], \{ type: "image\/png" \}\)\)/.test(block),
  },
];
for (const check of checks) console.log(`  ${check.ok ? "✓" : "✗"} ${check.what}`);
const missing = checks.filter((check) => !check.ok);
if (missing.length > 0) {
  console.error(`  ✗ ${missing.length} 处缺失 ⇒ 本地重采样对自家裸 RGBA 位图不工作（外部审计 S-11）`);
  process.exit(1);
}
console.log("✓ 本地 resample 按 mime 分流（结构检查：只证明分流在，不声称验证运行时）");
