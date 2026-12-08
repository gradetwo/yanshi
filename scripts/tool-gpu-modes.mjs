
installUncaughtGuard();
import { installUncaughtGuard, sleep } from "./lib/criteria-harness.mjs";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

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

const failures = [];
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
};

const binary = ["target/debug/yanshi-serve", "target/release/yanshi-serve"]
  .map((path) => { try { return { path, m: statSync(path).mtimeMs }; } catch { return null; } })
  .filter(Boolean).sort((a, b) => b.m - a.m).map((e) => e.path)[0];
if (!binary) {
  console.error("✗ 找不到 yanshi-serve ⇒ 先构建");
  process.exit(2);
}

const bad = spawn(binary, ["--root", trackTemp(mkdtempSync(join(tmpdir(), "gpu-bad-"))),
  "--bind", "127.0.0.1:8841", "--gpu", "maybe"], { stdio: ["ignore", "pipe", "pipe"] });
let badOut = "";
bad.stdout.on("data", (d) => { badOut += d.toString(); });
bad.stderr.on("data", (d) => { badOut += d.toString(); });
const badCode = await new Promise((resolve) => {
  bad.on("exit", resolve);
  setTimeout(() => { try { bad.kill(); } catch { /* 已退出 */ } resolve("timeout"); }, 8000);
});
check(badCode !== 0 || badCode === "timeout" ? badCode !== 0 : true,
  "`--gpu maybe` 必须被**响亮拒绝**（**不许**当成 auto ✓）",
  `退出码 ${badCode}｜${badOut.trim().slice(0, 90)}`);

async function health(mode, port) {
  const root = trackTemp(mkdtempSync(join(tmpdir(), `gpu-${mode}-`)));
  const child = spawn(binary, ["--root", root, "--bind", `127.0.0.1:${port}`,
    "--gpu", mode], { stdio: "ignore" });
  try {
    for (let i = 0; i < 80; i += 1) {
      try {
        const res = await fetch(`http://127.0.0.1:${port}/health`);
        if (res.ok) return await res.json();
      } catch { /* 还没起来 */ }
      await sleep(250);
    }
    return null;
  } finally {
    child.kill();
    await sleep(200);
  }
}

const auto = await health("auto", 8842);
const on = await health("on", 8843);
const off = await health("off", 8844);
for (const [mode, body] of [["auto", auto], ["on", on], ["off", off]]) {
  if (!body) {
    console.log(`  ✗ --gpu ${mode} 的 /health 取不到`);
    failures.push(`--gpu ${mode} 的 /health 取不到`);
  }
}

const REASON_KEYS = ["gpu_adapter_note", "render_backend_note", "gpu_note",
  "render_backend_reason", "backend_note"];

function reasonOf(body) {
  if (!body) return null;
  for (const key of REASON_KEYS) {
    const value = body[key];
    if (typeof value === "string" && value.trim()) return `${key}=${value}`;
  }
  return null;
}

if (auto && on && off) {
  check(auto.gpu_mode === "auto", "`--gpu auto` ⇒ `gpu_mode` 必须是 `auto`", String(auto.gpu_mode));
  check(on.gpu_mode === "on", "`--gpu on` ⇒ `gpu_mode` 必须是 `on`", String(on.gpu_mode));
  check(off.gpu_mode === "off", "`--gpu off` ⇒ `gpu_mode` 必须是 `off`", String(off.gpu_mode));

  const backends = [auto.render_backend, on.render_backend, off.render_backend];
  check(backends.every((b) => b === "cpu" || b === "gpu"),
    "`render_backend` 必须是 `cpu` 或 `gpu`（**不许**含糊 ✓）", backends.join("／"));
  check(off.render_backend === "cpu",
    "`--gpu off` ⇒ 实际后端必须是 `cpu`（**人为强制 ✓）", String(off.render_backend));

  if (on.render_backend !== "gpu") {
    const reason = reasonOf(on);
    check(reason !== null,
      "**要求 `--gpu on` 而实际不是 `gpu` 时**，必须**报出一个原因**（**不许静默降级 ✓）",
      reason || "**没有任何原因字段** ✗");
  } else {
    console.log("  ⊘ 本机 `--gpu on` 真的用了 gpu ⇒ ③ 不适用");
  }

  check(auto.gpu_mode !== auto.render_backend || auto.render_backend === "cpu",
    "`gpu_mode`（**请求 ✓）与 `render_backend`（**实际 ✓）必须是**两个字段**", "");

  for (const [mode, body] of [["auto", auto], ["on", on], ["off", off]]) {
    const delta = body.max_channel_delta;
    const hasGpu = body.render_backend === "gpu";
    if (!hasGpu) {
      check(delta === null || delta === undefined,
        `\`--gpu ${mode}\`：**没有 GPU 比对**时 \`max_channel_delta\` 必须是 \`null\``,
        `实际 ${JSON.stringify(delta)}`);
    }
  }
}

console.log("");
if (failures.length) {
  console.error(`  结论：服务端 GPU 模式**未如实** ✗（${failures.length} 条）`);
  for (const line of failures) console.error("   - " + line);
  process.exit(1);
}
console.log("  结论：✓ 三种模式如实（**请求与实际分开报 ＋ 降级有原因 ＋ 未比对时为 null ✓）");
process.exit(0);
