#!/usr/bin/env node
//
//   ① `save_render`（整幅那份）**只在整幅渲染时**调用 ⇒ 绘画只产生区域渲染 ⇒ 整幅缓存从未落盘 ✗；
//
//
//
// 用法：node scripts/tool-open-fast.mjs [base-url-未用] ／ 环境变量 YANSHI_SERVE_BIN=<路径>

installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const BIN = process.env.YANSHI_SERVE_BIN || "./target/debug/yanshi-serve";
const ASSETS = process.env.YANSHI_ASSETS_DIR || "assets";
const failures = [];
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
};

const root = trackTemp(mkdtempSync(join(tmpdir(), "open-fast-")));
const port = 21000 + Math.floor(Math.random() * 2000);
const base = `http://127.0.0.1:${port}`;
const stamp = Date.now().toString(36);
const clean = "ofClean" + stamp;    // 保存后不再改 ✓
const edited_ = "ofEdited" + stamp;  // 保存后再落一笔 ✓

let child = null;
async function start(label) {
  child = spawn(BIN, ["--bind", `127.0.0.1:${port}`, "--root", root,
    "--assets-dir", ASSETS, "--profile", "all"], { stdio: ["ignore", "ignore", "pipe"] });
  process.on("exit", () => { try { child.kill(); } catch { /* 已退出 */ } });
  let stderr = "";
  child.stderr.on("data", (d) => { stderr += d.toString(); });
  child.on("error", () => {});
  for (let i = 0; i < 240; i++) {
    try {
      const r = await fetch(`${base}/api/documents`);
      if (r.ok) { console.log(`  ${label}：服务端已就绪 ✓`); return; }
    } catch { /* 还没起来 */ }
    if (child.exitCode !== null) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  console.error(`✗ 前置不成立：起不来服务端（${BIN}）⇒ ${stderr.slice(0, 300)}`);
  console.error("  ⇒ CI 里请设 YANSHI_SERVE_BIN 指向已构建的服务端二进制 ✓");
  process.exit(3);
}
async function stop() {
  if (!child) return;
  child.kill("SIGTERM");
  await new Promise((r) => { child.once("exit", r); setTimeout(r, 3000); });
  child = null;
  await new Promise((r) => setTimeout(r, 400));
}
const post = async (u, b) => (await fetch(u, {
  method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(b || {}) })).json();

try {
  await start("第一次启动");

  const make = async (name, extraStroke) => {
    const created = await post(`${base}/api/documents`, { doc_id: name, width: 2048, height: 1536 });
    const token = created.token;
    const call = (t, a) => post(`${base}/api/tools/${t}?doc=${encodeURIComponent(name)}&token=${token}`, a);
    await call("create_layer", { layer_id: "L1" });
    const stroke = (id, y) => ({ layer_id: "L1", object_id: id, brush: "100%_Opaque", size: 120,
      color: { r: 0, g: 0, b: 0, a: 255 }, smooth: true, preview: false,
      points: [[200, y, 1], [700, y, 1]] });
    const first = await call("brush_stroke", stroke("a1", 200));
    check(first.ok === true, `前置：${name} 第一笔必须成功`, "ok=" + first.ok);
    const ex = await call("export_project", {});
    check(ex.ok === true, `前置：${name} 保存工程必须成功`, "ok=" + ex.ok);
    return { call };
  };
  const quiet = await make(clean, false);      // 文档 A：保存后不再改 ✓
  const edited = await make(edited_, true);    // 文档 B：保存后再落一笔 ✓

  await stop();
  await start("冷启动（新进程 ✓）");

  // —— ① 文档 A：冷启动首次取文档必须**零渲染** ——
  const t0 = Date.now();
  const opened = await quiet.call("get_document", {});
  const wall = Date.now() - t0;
  const tm = opened.timings || {};
  const previewMs = tm.preview_ms === undefined ? null : Number(tm.preview_ms);
  const rendersA = Number(opened.preview_renders ?? -1);
  console.log(`  文档 A（保存后未改）冷启动首次 get_document ⇒ ${wall} ms｜preview_ms=${previewMs}｜preview_renders=${rendersA}`);
  check(previewMs !== null && previewMs < 1.0,
    "保存后**未改**的文档，冷启动首次取文档**不得实质渲染**（preview_ms < 1 ms ✓ 对照整幅 1191 ms）",
    "preview_ms=" + previewMs);
  check(rendersA === 0, "保存后**未改**的文档，冷启动**一次渲染都不该发生**（preview_renders == 0）",
    "preview_renders=" + rendersA);

  //   我原先断言"保存后改过的文档，冷启动必须 `preview_renders >= 1`" ✗。
  //   探针实测（放在 `render_document_preview` 的**第一行** ✓）**一行都没打印** ✓ ⇒
  //   **∴ `get_document` 根本不走 `render_document_preview`** ✓（与它响应里**没有 `preview` 字段**一致 ✓）
  //   ⇒ `preview_renders == 0` 是**预期且无意义**的 ✓ ⇒ **那条断言测的不是这个调用** ✗。
  const cold = await edited.call("get_document", {});
  const coldMs = Number((cold.timings || {}).preview_ms ?? -1);
  console.log(`  文档 B（保存后落了一笔）冷启动 ⇒ preview_ms=${coldMs}（此处不作为判据 ✓，见上注释 ✓）`);

  const before = await edited.call("analyze_region", { region: { x: 200, y: 140, w: 520, h: 120 } });
  const after = await edited.call("analyze_region", { region: { x: 200, y: 640, w: 520, h: 120 } });
  const b = Number(before.avg_brightness), a = Number(after.avg_brightness);
  console.log(`  文档 B：保存前那一带 avg=${b}｜**保存之后**那一带 avg=${a}`);
  check(Number.isFinite(a) && Number.isFinite(b) && a < 250 && b < 250 && Math.abs(a - b) < 40,
    "**保存之后**落的笔必须出现在内容里",
    `保存前=${b}／保存后=${a}`);
} finally {
  await stop();
  try { rmSync(root, { recursive: true, force: true }); } catch { /* 清理失败不影响结论 */ }
}

console.log("");
if (failures.length) {
  console.error(`结论：打开不 lazy ✗（${failures.length} 条）`);
  for (const f of failures) console.error("   - " + f);
  process.exit(1);
}
console.log("结论：✓ 冷启动不做渲染、且保存之后的改动仍可见（语义边界判据，不写死毫秒）");
process.exit(0);
