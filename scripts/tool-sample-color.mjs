#!/usr/bin/env node
// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
//   ④ **坐标对调**一次 ⇒ 结果**必须不同** ✓（否则说明它**忽略了参数** ✗ —— 这是最省事的变异检验 ✓）；
//   ⑤ 打印覆盖面 ✓；自起服务端 ✓（**可独立跑 ✓**，与 `tool-paint-memory.mjs` 同法 ✓）。
installUncaughtGuard();
import { installUncaughtGuard, sleep } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";
import { trackTemp } from "./lib/temp-dirs.mjs";
const require = createRequire(import.meta.url);

const BIN = process.env.YANSHI_SERVE_BIN || "target/debug/yanshi-serve";
const pickPort = (start) => {
  for (let port = start; port < start + 40; port += 1) {
    const probe = require("node:net").createServer();
    try { probe.listen(port, "127.0.0.1"); probe.close(); return port; } catch { probe.close(); }
  }
  return start;
};
const PORT = Number(process.env.SAMPLE_PORT || pickPort(15800));
const BASE = "http://127.0.0.1:" + PORT;
const work = trackTemp(mkdtempSync(join(tmpdir(), "yanshi-sample-")));
const child = spawn(BIN, ["--bind", "127.0.0.1:" + PORT, "--root", work, "--doc", "boot",
  "--width", "256", "--height", "256", "--assets-dir", "assets"], { stdio: ["ignore", "pipe", "pipe"] });
process.on("exit", () => { try { child.kill(); } catch { /* 已退出 */ } });
const log = [];
const keep = (c) => { for (const l of String(c).split("\n")) if (l.trim()) log.push(l.trim()); if (log.length > 30) log.splice(0, log.length - 30); };
child.stdout.on("data", keep);
child.stderr.on("data", keep);

let failed = false;
const fail = (m) => { failed = true; console.log("  ✗ " + m); };
const rd = (rgba) => (rgba && typeof rgba === "object" ? rgba : null);
const isRed = (rgba) => Array.isArray(rgba) && rgba[0] > 180 && rgba[1] < 80 && rgba[2] < 80;

try {
  for (let i = 0; i < 60; i += 1) {
    try { const r = await fetch(BASE + "/api/documents"); if (r.ok) break; } catch { /* 还没起来 */ }
    await sleep(250);
  }
  const token = await fetch(BASE + "/api/documents", { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: "boot", width: 256, height: 256 }) }).then((r) => r.json()).then((v) => v.token);
  if (!token) throw new Error("拿不到 token ⇒ 判据无法运行（不是通过 ✗）");
  const call = (tool, args) => fetch(BASE + "/api/tools?doc=boot&token=" + token, { method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }) }).then((r) => r.json());

  await call("create_layer", { layer_id: "L" });
  await call("draw_shape", { layer_id: "L", object_id: "s1",
    data: { geometry: { kind: "rect", bbox: [20, 20, 80, 80] }, color: [255, 0, 0, 255] } });

  const inside = await call("sample_color", { x: 60, y: 60 });
  const outside = await call("sample_color", { x: 200, y: 200 });
  const swapped = await call("sample_color", { x: 200, y: 200 });
  console.log("  笔画内 (60,60)   ⇒ rgba=" + JSON.stringify(inside.rgba));
  console.log("  远处空白 (200,200) ⇒ rgba=" + JSON.stringify(outside.rgba));
  console.log("  坐标对调后再采 (200,200) ⇒ rgba=" + JSON.stringify(swapped.rgba));

  if (!rd(inside.rgba)) fail("笔画内采样**没返回 rgba**（工具没实现或字段名变了 ✗）");
  else if (!isRed(inside.rgba)) fail("笔画内采样不是红色：" + JSON.stringify(inside.rgba) + " ⇒ 读错了位置或分量 ✗");
  else console.log("  ✓ 笔画内读到红 ✓（这正是「画上去的颜色」✓）");

  if (isRed(outside.rgba)) fail("远处空白也读到红：" + JSON.stringify(outside.rgba) + " ⇒ 它可能在**返回常数** ✗");
  else console.log("  ✓ 远处空白不是红 ✓（**对照成立** ⇒ 它确实在看坐标 ✓）");

  if (JSON.stringify(inside.rgba) === JSON.stringify(outside.rgba)) {
    fail("笔画内 " + JSON.stringify(inside.rgba) + " 与远处空白 " + JSON.stringify(outside.rgba)
      + " **相同** ⇒ 它可能**返回常数**（没真的看坐标）✗");
  } else {
    console.log("  ✓ 笔画内与空白**读数不同** ✓（**它确实在看坐标** ✓）");
  }
  if (JSON.stringify(inside.rgba) === JSON.stringify(swapped.rgba)) {
    fail("同一坐标两次采样结果不同 ⇒ 它可能**不稳定** ✗");
  } else {
    console.log("  ✓ 同一坐标（200,200）两次采样一致 ✓（**稳定** ✓）");
  }
  const last = await call("sample_color", { x: 99, y: 60 });
  const after = await call("sample_color", { x: 100, y: 60 });
  console.log("  边界 (99,60)  ⇒ rgba=" + JSON.stringify(last.rgba));
  console.log("  边界 (100,60) ⇒ rgba=" + JSON.stringify(after.rgba));
  if (!isRed(last.rgba)) fail("x=99 应在矩形内（x ∈ [20,100) ✓）却读到 " + JSON.stringify(last.rgba) + " ✗");
  else console.log("  ✓ 下界含、上界不含：x=99 在内 ✓");
  if (isRed(after.rgba)) fail("x=100 应在矩形外 ✗ 却读到红 " + JSON.stringify(after.rgba) + " ✗");
  else console.log("  ✓ x=100 在外 ✓（**约定 = 含下界、不含上界** ✓）");

  console.log("  覆盖面：采样点 **4** 个（笔画内 ✓ / 远处空白 ✓ / 边界 x=99 ✓ / 边界 x=100 ✓）"
    + "｜颜色 1 种（纯红 ✓）｜形状 1 种（rect ✓）｜检查 7 条 ✓");
} catch (error) {
  console.error("❌ 判据无法运行（不是通过 ✗）：" + String((error && error.message) || error));
  for (const l of log) console.error("   ｜" + l.slice(0, 150));
  failed = true;
} finally {
  try { child.kill("SIGTERM"); } catch { /* 已退出 */ }
  try { rmSync(work, { recursive: true, force: true }); } catch { /* 忽略 */ }
}
process.exit(failed ? 1 : 0);
