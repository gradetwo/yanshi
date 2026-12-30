#!/usr/bin/env node

installUncaughtGuard();
import { installUncaughtGuard, sleep, findServeBinary } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { mkdtempSync, existsSync, statSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const BIN = findServeBinary();
console.log(`  二进制：${BIN}（mtime ${statSync(BIN).mtime.toISOString()}）`);
const port = 18700 + Math.floor(Math.random() * 120);
const ROOT = trackTemp(mkdtempSync(join(tmpdir(), "expfaildel-")));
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
  const doc = "expfaildel_doc";
  const token = (await (await fetch(`${base}/api/documents`, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 64, height: 64 }) })).json()).token;
  const call = async (tool, args) => (await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}) })).json();
  await call("create_layer", { layer_id: "L", name: "L" });
  const targetA = join(ROOT, "stale_a.yanshi");
  writeFileSync(targetA, "old export");
  const failedA = await call("export_project", { path: targetA, blob_bundle_mode: "bogus" });
  check(failedA.ok === false, "export_project 参数非法必须失败", JSON.stringify(failedA).slice(0, 120));
  check(!existsSync(targetA), "失败时目标路径不许留下旧文件（export_project）", `目标 ${targetA}`);
  const targetGuard = join(ROOT, "stale_guard.yanshi");
  writeFileSync(targetGuard, "other doc export");
  const rejectedCross = await call("export_project", { path: targetGuard, doc_id: "doc_nope" });
  check(rejectedCross.ok === false, "export_project 跨文档越权必须失败", JSON.stringify(rejectedCross).slice(0, 120));
  check(existsSync(targetGuard), "越权被拒时不得删除既有目标文件（export_project）", `目标 ${targetGuard}`);
  const targetB = join(ROOT, "stale_b.png");
  writeFileSync(targetB, "old png");
  const failedB = await call("export_png", { path: targetB, width: 32 });
  check(failedB.ok === false, "export_png 参数非法必须失败", JSON.stringify(failedB).slice(0, 120));
  check(!existsSync(targetB), "失败时目标路径不许留下旧文件（export_png）", `目标 ${targetB}`);
  const targetC = join(ROOT, "good.yanshi");
  const exported = await call("export_project", { path: targetC, include_bitmaps: true });
  check(exported.ok === true, "成功导出必须 ok:true", JSON.stringify(exported).slice(0, 120));
  check(existsSync(targetC), "成功导出后文件必须在", `目标 ${targetC}`);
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
console.log(failed === 0 ? "  结论：导出失败删目标文件 ✓" : `  结论：导出失败仍留旧文件 ✗（${failed} 条）`);
process.exit(failed === 0 ? 0 : 1);
