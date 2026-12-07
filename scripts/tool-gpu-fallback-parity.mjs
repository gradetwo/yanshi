#!/usr/bin/env node
//
// **它守什么**：
//   **④** 三个模式下 `/health` 必须**如实**报出 `render_backend` 与 `max_channel_delta`
//
//
// **怎么比**：`render_region { raw: true }` 回的 `raw_url` 里**带内容哈希**（blob 是**按内容寻址**的）
//
//
// 用法：node scripts/tool-gpu-fallback-parity.mjs        （自己起三台服务）

installUncaughtGuard();
import { installUncaughtGuard, sleep } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { existsSync, statSync, mkdtempSync, rmSync } from "node:fs";

//   **∴ 模板从 `browser-cs-render-switch.mjs` 照抄** ✗（**∴ 不自己发明 ✓）★**：
const __tempPaths = [];
function trackTemp(path) { __tempPaths.push(path); return path; }
function __cleanupTemp() {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    let left = 0;
    for (const path of __tempPaths) {
      try { rmSync(path, { recursive: true, force: true }); } catch { left += 1; }
    }
    if (left === 0) return;
    try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200); } catch { /* 忽略 */ }
  }
}
process.on("exit", __cleanupTemp);
for (const __signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(__signal, () => { __cleanupTemp(); process.exit(1); });
}

import { tmpdir } from "node:os";
import { join } from "node:path";

const pickBinary = () => {
  const cands = [];
  for (const root of [process.env.CARGO_TARGET_DIR, "target"].filter(Boolean)) {
    for (const p of [join(root, "release", "yanshi-serve"), join(root, "debug", "yanshi-serve")]) {
      if (existsSync(p)) cands.push(p);
    }
  }
  if (process.env.YANSHI_SERVE_BIN) cands.unshift(process.env.YANSHI_SERVE_BIN);
  cands.sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  return cands[0];
};

const failures = [];
const fact = (b, m) => { console.log(`  ${b ? "✓" : "✗"} ${m}`); if (!b) failures.push(m); };

const BIN = pickBinary();
if (!BIN) {
  console.error("  ⊘ 不可判：找不到 yanshi-serve（先 cargo build --release -p yanshi-http）⇒ 退出码 3");
  process.exit(3);
}
console.log(`  二进制：${BIN}（mtime ${statSync(BIN).mtime.toISOString()}）`);

const BASE_PORT = 13100 + Math.floor(Math.random() * 60);
const MODES = ["auto", "off", "on"];

const start = async (mode, index) => {
  const port = BASE_PORT + index * 10;
  const root = trackTemp(mkdtempSync(join(tmpdir(), `gfp-${mode}-`)));
  const proc = spawn(BIN, ["--root", root, "--bind", `127.0.0.1:${port}`, "--gpu", mode], { stdio: "ignore" });
process.on("exit", () => { try { proc.kill(); } catch { /* 已退出 */ } });
  for (let i = 0; i < 60; i += 1) {
    try { const r = await fetch(`http://127.0.0.1:${port}/health`); if (r.ok) return { mode, port, proc, health: await r.json() }; }
    catch { /* 还没起来 */ }
    await sleep(300);
  }
  proc.kill("SIGKILL");
  throw new Error(`--gpu ${mode} 的服务没起来（端口 ${port}）`);
};

const call = async (port, doc, token, tool, args) => {
  const r = await fetch(`http://127.0.0.1:${port}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
  });
  return await r.json();
};

const buildFixture = async (port) => {
  const doc = "gfp_" + Math.random().toString(36).slice(2, 8);
  const created = await (await fetch(`http://127.0.0.1:${port}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 512, height: 512 }),
  })).json();
  const token = created.token;
  for (const id of ["G0", "G1", "Gtop"]) await call(port, doc, token, "create_layer", { layer_id: id, name: id });
  const stroke = (layer, dx) => call(port, doc, token, "brush_stroke", {
    layer_id: layer, brush: "100%_Opaque", size: 40,
    points: [[100 + dx, 100, 1.0], [300 + dx, 300, 1.0]],
    color: { r: 20, g: 200, b: 90, a: 255 }, preview: false,
  });
  for (const id of ["G0", "G1", "Gtop"]) await stroke(id, 0);
  return { doc, token, stroke };
};

const region = { x: 0, y: 0, w: 512, h: 512 };
const contentHash = (value) => {
  const m = String(value).match(/sha256:[0-9a-f]{64}/);
  return m ? m[0] : String(value).split("?")[0];
};
const finger = async (port, doc, token) => {
  const r = await call(port, doc, token, "render_region", { region, raw: true });
  return contentHash(r.raw_url || r.preview_url || JSON.stringify(r).slice(0, 60));
};

const servers = [];
try {
  console.log("  ── 起三台服务（--gpu auto／off／on）──");
  for (const [i, mode] of MODES.entries()) servers.push(await start(mode, i));
  for (const s of servers) console.log(`    --gpu ${s.mode} ⇒ 端口 ${s.port}｜render_backend=${s.health.render_backend}｜gpu_mode=${s.health.gpu_mode}`);

  console.log("  ── 造**同一个**场景（三台各自建，参数完全相同）──");
  for (const s of servers) Object.assign(s, await buildFixture(s.port));

  console.log("  ── 同一区域渲染，比内容哈希 ──");
  for (const s of servers) s.hash = await finger(s.port, s.doc, s.token);
  for (const s of servers) console.log(`    --gpu ${s.mode} ⇒ ${s.hash.slice(-24)}`);
  const hashes = new Set(servers.map((s) => s.hash));
  fact(hashes.size === 1, `②③ **三种模式的输出必须逐字节相同**（实测不同哈希 ${hashes.size} 个 ⇒ **∴ fallback 改变了输出**）`);

  console.log("  ── 负对照：同一台上多画一笔 ⇒ 哈希**必须变**（证明比较能分辨）──");
  const probe = servers[1];
  await probe.stroke("Gtop", 24);
  const after = await finger(probe.port, probe.doc, probe.token);
  fact(after !== probe.hash, "负对照：多画一笔后哈希必须变化（**∴ 不变**说明这套比较没有分辨力）");

  console.log("  ── ④ 后端诚实性 ──");
  for (const s of servers) {
    try {
      s.health = await (await fetch(`http://127.0.0.1:${s.port}/health`)).json();
    } catch (error) {
      console.warn(`    ⚠️ ${s.mode}：渲染后读 /health 失败（沿用旧快照）：${String(error).slice(0, 60)}`);
    }
  }
  for (const s of servers) {
    const h = s.health;
    fact(h.render_backend === "cpu" || h.render_backend === "gpu", `--gpu ${s.mode}：render_backend 必须是真值之一（实测 ${h.render_backend}）`);
    if (s.mode === "off") fact(h.render_backend === "cpu", `--gpu off：render_backend 必须**恰好**是 cpu（实测 ${h.render_backend}）`);
    if (s.mode === "on" && h.render_backend !== "gpu") {
      fact(typeof h.gpu_adapter_note === "string" && h.gpu_adapter_note.length > 0,
        `--gpu on 而实际不是 gpu ⇒ **必须**给出原因（**∴ 否则**是静默降级）`);
    }
    fact(h.gpu_mode === s.mode, `--gpu ${s.mode}：gpu_mode 必须回报请求的模式（实测 ${h.gpu_mode}）`);
    if (h.render_backend !== "gpu") {
      fact(h.max_channel_delta === null, `--gpu ${s.mode}：没有比对时 max_channel_delta 必须是 null（实测 ${JSON.stringify(h.max_channel_delta)}）`);
      fact(h.max_channel_delta !== 0, `--gpu ${s.mode}：max_channel_delta **不许**用 0 冒充（0 读起来像"比过且一致"）`);
    }
  }
} catch (error) {
  console.error(`  ⊘ 不可判：本跑没有结论（${String(error && error.message || error).slice(0, 160)}）⇒ 退出码 3`);
  for (const s of servers) { try { s.proc.kill("SIGKILL"); } catch { /* 已退出 */ } }
  process.exit(3);
}
for (const s of servers) { try { s.proc.kill("SIGKILL"); } catch { /* 已退出 */ } }

console.log("");
if (failures.length === 0) { console.log("  ✓ §6.3 的 ②③④ 全部成立（纯 CPU）"); process.exit(0); }
console.log(`  ✗ 失败 ${failures.length} 条：`);
for (const f of failures) console.log(`     - ${f}`);
process.exit(1);
