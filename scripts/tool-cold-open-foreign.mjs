#!/usr/bin/env node
//
//
// **用法**：node scripts/tool-cold-open-foreign.mjs <含 docs/<doc_id>/ 的 root> [期望的最小 head_seq]
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { spawn } from "node:child_process";

// **∴ 缺二进制 ⇒ 前提不成立**✗：`spawn` 对不存在的路径会 emit `error` ⇒ **未捕获 ⇒ 退出码 1** ✗
const serveBin = () => {
  const path = process.env.YANSHI_SERVE_BIN || "target/release/yanshi-serve";
  if (!existsSync(path)) {
    console.error(`❌ 判不了：找不到 ${path}（先 cargo build --release -p yanshi-http）⇒ 退出码 3`);
    process.exit(3);
  }
  return path;
};
let root = process.argv[2];
let minSeq = 1;
const givenIsDir = root && existsSync(root) && !/^https?:\/\//.test(root);
if (givenIsDir) {
  minSeq = Number(process.argv[3] || 1);
} else {
  const { mkdtempSync, mkdirSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { trackTemp } = await import("./lib/temp-dirs.mjs");
  root = trackTemp(mkdtempSync(join(tmpdir(), "cold-foreign-")));
  mkdirSync(join(root, "docs"), { recursive: true });
  const bin0 = serveBin();
  const p0 = Number(process.env.YANSHI_FOREIGN_BOOT_PORT || 8839);
  const boot = spawn(bin0, ["--bind", `127.0.0.1:${p0}`, "--root", root, "--no-wasm"], { stdio: "ignore" });
  try {
    let up = false;
    for (let i = 0; i < 80; i += 1) {
      await new Promise((r) => setTimeout(r, 250));
      try { if ((await fetch(`http://127.0.0.1:${p0}/health`)).ok) { up = true; break; } } catch { /* 还没起来 */ }
    }
    if (!up) { console.error("❌ 判不了：自备 fixture 的服务起不来 ⇒ 退出码 3"); process.exit(3); }
    const j = (p, body) => fetch(`http://127.0.0.1:${p0}${p}`, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
    });
    const made = await (await j("/api/documents", { doc_id: "foreign_fixture", width: 300, height: 200 })).json();
    if (!made.token) { console.error("❌ 判不了：造 fixture 建不出文档 ⇒ 退出码 3"); process.exit(3); }
    const tok = made.token;
    await j(`/api/tools/create_layer?doc=foreign_fixture&token=${tok}`, { layer_id: "L", name: "L" });
    for (const y of [60, 100, 140]) {
      await j(`/api/tools/brush_stroke?doc=foreign_fixture&token=${tok}`, {
        layer_id: "L", brush: "calligraphy.myb", size: 16, opacity: 1.0, color: [0.1, 0.1, 0.1],
        points: [[40, y, 0.9], [260, y, 0.9]], preview: false, wait_for_render: false });
    }
    console.log("  · 自备 fixture 已建成（3 笔）⇒ 杀掉服务，让 atoms 落盘");
  } finally {
    try { boot.kill("SIGKILL"); } catch { /* 已退出 */ }
    await new Promise((r) => setTimeout(r, 800));
  }
}
const docsDir = join(root, "docs");
if (!existsSync(docsDir)) {
  console.error(`❌ 判不了：${docsDir} 下没有 docs/ ⇒ 退出码 3`);
  process.exit(3);
}
const ids = readdirSync(docsDir).filter((n) => existsSync(join(docsDir, n, "atoms.jsonl")));
if (!ids.length) {
  console.error("❌ 判不了：docs/ 下没有含 atoms.jsonl 的工程 ⇒ 退出码 3");
  process.exit(3);
}
const bin = serveBin();
const port = Number(process.env.YANSHI_FOREIGN_PORT || 8840);
const srv = spawn(bin, ["--bind", `127.0.0.1:${port}`, "--root", root, "--no-wasm"], { stdio: "ignore" });
process.on("exit", () => { try { srv.kill(); } catch { /* 已退出 */ } });
const cleanup = () => { try { srv.kill(); } catch { /* 已退出 */ } };

let list = null;
for (let i = 0; i < 80; i += 1) {
  await new Promise((r) => setTimeout(r, 250));
  try {
    const res = await fetch(`http://127.0.0.1:${port}/api/documents`);
    if (res.ok) { list = await res.json(); break; }
  } catch { /* 还没起来 */ }
}
if (!list) { console.error("❌ 判不了：服务起不来／拿不到文档列表 ⇒ 退出码 3"); cleanup(); process.exit(3); }

const docs = (list.documents || []).filter((d) => ids.includes(d.doc_id));
if (!docs.length) { console.error("❌ 判不了：列表里没有这些工程 ⇒ 退出码 3"); cleanup(); process.exit(3); }
let bad = 0;
for (const d of docs) {
  const ok = (d.layers | 0) > 0 && (d.objects | 0) > 0 && (d.head_seq | 0) >= minSeq && d.persisted === true;
  console.log(`  ${ok ? "✓" : "✗"} ${d.doc_id} ⇒ 层 ${d.layers}｜对象 ${d.objects}｜head_seq ${d.head_seq}` +
    `｜${d.width}×${d.height}｜persisted=${d.persisted}`);
  if (!ok) bad += 1;
}
cleanup();
if (bad) { console.error(`❌ 有 ${bad} 份外部工程的冷开状态不对（层/对象/seq 丢了 ⇒ **这是产品失败**）`); process.exit(1); }
console.log(`✓ 外部工程冷开正确 ✓：${docs.length} 份，层/对象/head_seq 都在 ✓（≥${minSeq}）`);
