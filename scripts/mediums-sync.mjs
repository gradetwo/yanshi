#!/usr/bin/env node
//
//
//
//
import { copyFileSync, existsSync, mkdirSync, statSync } from "node:fs";
import { join } from "node:path";

const SRC = process.argv[2] || "target/wasm32-unknown-unknown/release";
const DST = "assets/mediums";
const PAIRS = [
  ["yanshi_medium_oil.wasm", "oil.wasm"],
  ["yanshi_medium_watercolor.wasm", "watercolor.wasm"],
  ["yanshi_medium_marker.wasm", "marker.wasm"],
  ["yanshi_medium_pencil.wasm", "pencil.wasm"],
  ["yanshi_medium_pixel.wasm", "pixel.wasm"],
  ["yanshi_medium_example.wasm", "example-dab.wasm"],
];

if (!existsSync(SRC)) {
  console.error("ERROR: 找不到 " + SRC);
  console.error("  先构建：cargo build --release --target wasm32-unknown-unknown -p yanshi-medium-oil -p yanshi-medium-watercolor -p yanshi-medium-marker -p yanshi-medium-pencil -p yanshi-medium-pixel -p yanshi-medium-example");
  process.exit(2);
}
mkdirSync(DST, { recursive: true });
let n = 0;
const missing = [];
for (const [from, to] of PAIRS) {
  const f = join(SRC, from);
  if (!existsSync(f) || statSync(f).size === 0) { missing.push(from); continue; }
  copyFileSync(f, join(DST, to));
  n += 1;
}
if (missing.length) {
  console.error("ERROR: 缺少构建产物：" + missing.join(" / "));
  process.exit(1);
}
console.log("OK: 已同步 " + n + " 个介质插件 => " + DST);
