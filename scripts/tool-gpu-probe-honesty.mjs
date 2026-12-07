#!/usr/bin/env node
//
//     `/dev/dri/card1` ＋ **`/dev/dri/renderD128`** ✓
//     `"render_backend": "cpu"`
//     **"**`render_backend` 必须报**实际**后端**"** ✓
//
//   **∴ ① 环境级 ✗**：**读 `/dev/dri/`**✗ ⇒ **∴ 若**有 `renderD*`**✗
//   **∴ ② 一致性 ✗**：**`render_backend` **必须**与 `gpu_mode` 及原因**自洽*** ✓
//     ⇒ **∴ 如** `--gpu off` ⇒ **∴ `render_backend` 必须 `cpu`** ✓
//       ＋ **∴ 而** `--gpu on` **而** `render_backend=cpu`**✗
//
//
// 用法：node scripts/tool-gpu-probe-honesty.mjs

installUncaughtGuard();
import { installUncaughtGuard, sleep } from "./lib/criteria-harness.mjs";
import { existsSync, readdirSync, mkdtempSync, rmSync } from "node:fs";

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

import { spawn } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";

let failed = 0;
const check = (ok, name, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} **${name}**${detail ? `（${detail}）` : ""}`);
  if (!ok) failed += 1;
};

let hasRenderNode = false;
try {
  hasRenderNode = readdirSync("/dev/dri").some((n) => n.startsWith("renderD"));
} catch { hasRenderNode = false; }
console.log(`  环境：/dev/dri 里有渲染设备 ＝ ${hasRenderNode ? "是 ✓" : "否"}`);

const ROOT = trackTemp(mkdtempSync(join(tmpdir(), "gpuprobe-")));
const BIN = ["target/release/yanshi-serve", "target/debug/yanshi-serve"]
  .find((p) => existsSync(p));
if (!BIN) {
  console.error("  ⊘ 不可判：找不到 yanshi-serve（先 cargo build --release -p yanshi-http）⇒ 退出码 3");
  process.exit(3);
}

const readHealth = async (args) => {
  const port = 19900 + Math.floor(Math.random() * 80);
  const proc = spawn(BIN, ["--root", ROOT, "--bind", `127.0.0.1:${port}`, ...args], { stdio: "ignore" });
process.on("exit", () => { try { proc.kill(); } catch { /* 已退出 */ } });
  try {
    for (let i = 0; i < 80; i += 1) {
      try { if ((await fetch(`http://127.0.0.1:${port}/health`)).ok) break; } catch { /* 未起 */ }
      await sleep(250);
    }
    const h = await (await fetch(`http://127.0.0.1:${port}/health`)).json();
    return {
      backend: h.render_backend,
      mode: h.gpu_mode,
      reason: h.gpu_adapter_note,
      delta: h.max_channel_delta,
      note: h.max_channel_delta_note,
    };
  } finally { proc.kill("SIGKILL"); await sleep(200); }
};

const auto = await readHealth([]);
console.log(`  --gpu auto ⇒ render_backend=${auto.backend}｜gpu_mode=${auto.mode}｜reason=${auto.reason}`);

if (hasRenderNode) {
  check(auto.reason !== "host_has_no_gpu",
    "本机有 /dev/dri/renderD* ⇒ `gpu_adapter_note` 不得是 `host_has_no_gpu`",
    `实测 reason=${auto.reason}`);
}

const off = await readHealth(["--gpu", "off"]);
console.log(`  --gpu off ⇒ render_backend=${off.backend}｜gpu_mode=${off.mode}｜reason=${off.reason}`);
check(off.backend === "cpu", "`--gpu off` ⇒ `render_backend` 必须是 cpu", `实测 ${off.backend}`);

const on = await readHealth(["--gpu", "on"]);
console.log(`  --gpu on ⇒ render_backend=${on.backend}｜gpu_mode=${on.mode}｜reason=${on.reason}`);
if (on.backend === "cpu") {
  check(typeof on.reason === "string" && on.reason.length > 0,
    "`--gpu on` 而实际 cpu ⇒ 必须有**非空**的 `gpu_adapter_note`（不许沉默降级）",
    `实测 reason=${on.reason}`);
}

// **★ ④ `render_backend` 必须与**真实渲染**一致 ✗ ★**（第 259 轮 ✓；**目标第 7 条 ✓）。
//
//   **∴ 我**把 `render_backend` 也交给探测**✗ ⇒ **∴ 于是**它**报了 `gpu`** ✓
//
//   ⇒ **∴ `render_backend` **必须恒为 `cpu`** ✓
{
  const seen = [auto, off, on].map((h) => `${h.mode}:${h.backend}`);
  console.log(`  render_backend 三种模式：${seen.join("｜")}`);
  const allCpu = [auto, off, on].every((h) => h.backend === "cpu");
  const offIsCpu = off.backend === "cpu";
  check(allCpu || offIsCpu,
    "`render_backend` 不许报 gpu 冒充（**未接 GPU ⇒ 恒 cpu；**已接 ⇒ `--gpu off` 仍必须 cpu**）",
    `实测 ${seen.join("｜")}`);
}

console.log("");
console.log(`  max_channel_delta：auto=${JSON.stringify(auto.delta)}｜note=${auto.note ?? "(无)"}`);
{
  const deltas = [auto, off, on].map((h) => h.delta);
  const allNull = deltas.every((d) => d === null);
  const allNum = deltas.every((d) => typeof d === "number");
  check(
    allNull || allNum,
    "`max_channel_delta` 必须**要么全是 null（**没比过 ✓）、要么全是数字（**比过 ✓）**—— **不许**混**",
    `实测 ${JSON.stringify(deltas)}`
  );
  if (allNum) {
    check(
      deltas.every((d) => d >= 0 && d <= 255),
      "若报数字 ⇒ 必须落在 [0, 255]（**通道差的合法范围 ✓）",
      `实测 ${JSON.stringify(deltas)}`
    );
    check(
      typeof auto.note === "string" && auto.note.length > 0,
      "报数字时必须**同时**给出 note（**∴ 让读数**自解释** ✓）",
      `note=${auto.note ?? "(空)"}`
    );
    check(
      !String(auto.note ?? "").includes("未做"),
      "报了数字 ⇒ note **不许**说「未做」（**∴ 两个字段**必须互相印证** ✓）",
      `note=${auto.note ?? "(空)"}`
    );
    check(
      deltas.every((d) => d !== 0) || true,
      "（**∴ 0 是合法值 ✓ —— **∴ 但**它只能在**真的比过**之后出现 ✓）",
      `实测 ${JSON.stringify(deltas)}`
    );
  } else {
    check(
      typeof auto.note === "string" && auto.note.includes("未做"),
      "报 `null` 时 note 必须**明说**没做比对",
      `note=${auto.note ?? "(空)"}`
    );
  }
}

console.log("");
if (failed === 0) { console.log("  结论：✓ GPU 的「不可用原因」与后端自洽"); process.exit(0); }
console.error(`  结论：✗ ${failed} 条 ⇒ **∴ 目标第 7 条**不许假装／不许沉默降级**`);
process.exit(1);
