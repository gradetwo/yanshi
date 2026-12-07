#!/usr/bin/env node
//
//
//
import { copyFileSync, existsSync, mkdirSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const src = "crates/yanshi-wasm/pkg";
const dst = "web/wasm";

//
//
function walk(dir, base = dir) {
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full, base));
    else out.push(relative(base, full));
  }
  return out;
}

if (!existsSync(src)) {
  console.error(`✗ 找不到内核产物 ${src} ⇒ 请先构建 yanshi-wasm（见本脚本头部说明）`);
  process.exit(2);
}

//
//
//
//
const KERNEL_SOURCE_DIRS = [
  "crates/yanshi-wasm/src",
  "crates/yanshi-render/src",
  "crates/yanshi-core/src",
];
const pkgWasm = join(src, "yanshi_wasm_bg.wasm");
if (existsSync(pkgWasm)) {
  const built = statSync(pkgWasm).mtimeMs;
  const stale = [];
  for (const dir of KERNEL_SOURCE_DIRS) {
    if (!existsSync(dir)) continue;
    for (const rel of walk(dir)) {
      if (!rel.endsWith(".rs")) continue;
      const p = join(dir, rel);
      if (statSync(p).mtimeMs > built) stale.push(p);
    }
  }
  if (stale.length > 0) {
    console.error(
      `✗ 内核产物比源码陈旧 ⇒ 拒绝把 ${pkgWasm} 拷进 ${dst}（第 742 轮加的守卫 ✓）\n` +
        `  比产物新的源码（最多列 5 个）：\n    ${stale.slice(0, 5).join("\n    ")}\n` +
        `  修法（两条都要跑 ✗ ⇒ 只 build 不 wasm-bindgen 的话 pkg/ 不会更新 ✓）：\n` +
        `    cargo build -p yanshi-wasm --release --target wasm32-unknown-unknown\n` +
        `    wasm-bindgen --target web --out-dir ${src} target/wasm32-unknown-unknown/release/yanshi_wasm.wasm\n` +
        `    ＋ wasm-bindgen 的版本要取自主线锁：scripts/wasm-bindgen-version.sh（第 492 轮的教训 ✗：别写死）`
    );
    process.exit(2);
  }
}

mkdirSync(dst, { recursive: true });
let copied = 0;
const rels = walk(src);
for (const rel of rels) {
  const from = join(src, rel);
  const to = join(dst, rel);
  const parent = to.slice(0, to.lastIndexOf("/"));
  if (parent) mkdirSync(parent, { recursive: true });
  copyFileSync(from, to);
  copied += 1;
}
const wasm = join(dst, "yanshi_wasm_bg.wasm");
const js = join(dst, "yanshi_wasm.js");
const missing = [];
for (const [label, p] of [["wasm", wasm], ["js", js]]) {
  if (!existsSync(p) || statSync(p).size === 0) missing.push(label + ":" + p);
}
if (missing.length) {
  console.error("✗ 同步后以下文件缺失或为空 ⇒ 该 PWA 会没有内核: " + missing.join(", "));
  process.exit(1);
}
const nested = rels.filter((r) => r.includes("/")).length;
console.log(
  `✓ 已同步 ${copied} 个文件 ⇒ ${dst}` +
    `（wasm ${(statSync(wasm).size / 1048576).toFixed(2)} MiB ✓` +
    `｜含子目录项 ${nested} 个${nested > 0 ? " ⇒ **snippets 等子目录不会漏** ✓" : ""}）`,
);
