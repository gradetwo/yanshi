#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **∴ 变异点 ✗**：**把 `include_bitmaps` 改成 `false`** ⇒ **∴ 判据必红** ✓

installUncaughtGuard();
import { installUncaughtGuard, sleep, findServeBinary } from "./lib/criteria-harness.mjs";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, existsSync, statSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const BIN = findServeBinary();
console.log(`  二进制：${BIN}（mtime ${statSync(BIN).mtime.toISOString()}）`);
const port = 18700 + Math.floor(Math.random() * 120);
const ROOT = trackTemp(mkdtempSync(join(tmpdir(), "expbm-")));
const base = `http://127.0.0.1:${port}`;
const proc = spawn(BIN, ["--root", ROOT, "--bind", `127.0.0.1:${port}`], { stdio: "ignore" });
process.on("exit", () => { try { proc.kill(); } catch { /* 已退出 */ } });
let failed = 0;
const check = (ok, name, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} **${name}**${detail ? `（${detail}）` : ""}`);
  if (!ok) failed += 1;
};
try {
  for (let i = 0; i < 80; i += 1) { try { if ((await fetch(`${base}/health`)).ok) break; } catch {} await sleep(250); }
  const doc = "expbm_doc";
  const token = (await (await fetch(`${base}/api/documents`, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 512, height: 512 }) })).json()).token;
  const call = async (tool, args) => (await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}) })).json();
  await call("create_layer", { layer_id: "L", name: "L" });
  const W = 64, H = 64;
  const px = Buffer.alloc(W * H * 4);
  for (let i = 0; i < W * H; i += 1) { px[i*4] = 200; px[i*4+1] = 40; px[i*4+2] = 90; px[i*4+3] = 255; }
  const up = await (await fetch(`${base}/api/blob?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "image/x-yanshi-raw" }, body: px })).json();
  const imp = await call("import_image", { layer_id: "L",
    bitmap: { blob_hash: up.blob_hash, size: up.size, mime_type: up.mime_type },
    region: { x: 0, y: 0, w: W, h: H } });
  if (imp.ok !== true) { console.error(`  ✗ 前置不成立：import_image ⇒ ${JSON.stringify(imp).slice(0, 160)}`); process.exit(2); }
  console.log(`  位图已导入：${up.blob_hash.slice(0, 22)}…（不可重放：raw ＋ 无配方）`);

  const path = join(ROOT, "expbm_pack.yanshi");
  const ex = await call("export_project", { path, include_bitmaps: true });
  if (ex.ok !== true) { console.error(`  ✗ 前置不成立：export_project ⇒ ${JSON.stringify(ex).slice(0, 200)}`); process.exit(2); }
  console.log(`  已导出 ⇒ ${path}`);

  const list = spawnSync("tar", ["-tzf", path], { encoding: "utf8", timeout: 90_000 }).stdout || "";
  const blobEntries = list.split("\n").filter((l) => l.includes("blobs/"));
  console.log("  ── tar 清单（前 24 行）──");
  console.log(`  包内 blobs/ 条目数 ＝ ${blobEntries.length}`);
  console.log("  ── tar 清单（前 24 行）──");
  for (const l of list.split("\n").slice(0, 24)) { if (l.trim()) console.log(`    ${l}`); }
  const wantSuffix0 = up.blob_hash.replace(/^sha256:/, "");
  const memberPath = `blobs/sha256/${wantSuffix0.slice(0, 2)}/${wantSuffix0.slice(2, 4)}/${wantSuffix0}`;
  const extracted = spawnSync("tar", ["-xOf", path, memberPath], { encoding: "buffer", maxBuffer: 1 << 28, timeout: 90_000 });
  const extractOk = extracted.status === 0 && (extracted.stdout || Buffer.alloc(0)).length > 0;
  console.log(`  按路径提取 ${memberPath.slice(0, 40)}… ⇒ ${extractOk ? "成功" : "失败"}（${(extracted.stdout || Buffer.alloc(0)).length} B）`);
  console.log("  ── BUILD-INFO ──");
  const bi = spawnSync("tar", ["-xOf", path, "BUILD-INFO"], { encoding: "utf8", timeout: 90_000 }).stdout || "";
  for (const l of bi.split("\n").filter((x) => /blob|bitmap/i.test(x))) console.log(`    ${l}`);
  check(blobEntries.length > 0 || extractOk,
    "导出 `include_bitmaps: true` 时，包内必须有 blobs/（不可重放的位图必须照装）",
    `列表 ${blobEntries.length} 条｜按路径提取 ${extractOk ? "成功" : "失败"}`);

  const wantSuffix = up.blob_hash.replace(/^sha256:/, "");
  const hit = blobEntries.some((e) => e.includes(wantSuffix.slice(0, 8)));
  check(hit || extractOk, "包内必须**包含那个不可重放位图**的 blob", `找 ${wantSuffix.slice(0, 12)}…`);
} catch (error) {
  console.error(`  ✗ 本跑没有结论：${String((error && error.message) || error).slice(0, 200)}`);
  proc.kill("SIGKILL");
  process.exit(2);
}
proc.kill("SIGKILL");
if (failed === 0) {
  rmSync(ROOT, { recursive: true, force: true });
} else {
  console.log(`  （现场保留：${ROOT}）`);
}
console.log("");
console.log(failed === 0 ? "  结论：导出带位图 ✓" : `  结论：导出**丢位图** ✗（${failed} 条）`);
process.exit(failed === 0 ? 0 : 1);
