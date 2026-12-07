#!/usr/bin/env node
//
//     ```
//     :68  > 支持 fallback CPU，且参数支持关闭 GPU。做不到一致就牺牲点一致性，
//     ```
//     ＋ **`docs/design/deployment-matrix.md:75`**：**⑤ 内核 WebGPU**（**WebGPU 可用则用；
//
//   **∴ ①** **内核产物 `crates/yanshi-wasm/pkg/yanshi_wasm_bg.wasm` 的大小 ≤ `LIMIT_BYTES`** ✓
//   **∴ ②** **`yanshi-wasm` 的依赖树里**必须**含 `yanshi-render`** ✓
//
// **∴ 变异点 ✗**：**把产物换成一份更大的**（**或**把 `LIMIT_BYTES` 调小**）⇒ **∴ 必红** ✓
//
// 用法：node scripts/tool-wasm-tree-no-wgpu.mjs
import { spawnSync } from "node:child_process";
import { existsSync, statSync } from "node:fs";

const LIMIT_BYTES = 6 * 1024 * 1024;
const WASM_ARTIFACT = "crates/yanshi-wasm/pkg/yanshi_wasm_bg.wasm";

spawnSync("cargo", ["metadata", "--format-version", "1"], {
  encoding: "utf8",
  timeout: 90_000,
  maxBuffer: 1 << 28,
  env: { ...process.env, CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR || "target" },
});

const r = spawnSync("cargo", ["tree", "-p", "yanshi-wasm", "-e", "normal", "--prefix", "none"], {
  encoding: "utf8",
  timeout: 90_000,
  maxBuffer: 1 << 28,
  env: { ...process.env, CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR || "target" },
});
if (r.status !== 0) {
  console.error(`  ✗ \`cargo tree\` 失败（退出码 ${r.status}）⇒ **∴ 本跑没有结论**`);
  console.error((r.stderr || "").split("\n").slice(0, 4).join("\n"));
  process.exit(2);
}
//   **∴ 实测的输出形 ✗**：**`yanshi-render v0.1.0 (/home/crow/yanshi/crates/yanshi-render)`** ✓
//     ⇒ **∴ 而**原来**用整行去匹配包名**✗ ⇒ **∴ 于是** `includes("yanshi-render")` **是 false** ✓
const pkgs = [...new Set(
  (r.stdout || "")
    .split("\n")
    .map((l) => l.replace(/\s*\(\*\)\s*$/, "").trim())
    .map((l) => l.split(/\s+/)[0]) // **∴ 包名 ＝ 第一词 ✓**
    .filter((l) => l && l !== "*")
)];
console.log(`  yanshi-wasm 的依赖树：${pkgs.length} 个包`);

let failed = 0;
const check = (ok, name, detail) => {
  if (ok) {
    console.log(`  ✓ ${name}（${detail}）`);
  } else {
    console.error(`  ✗ ${name}（${detail}）`);
    failed += 1;
  }
};

if (!existsSync(WASM_ARTIFACT)) {
  console.error(`  ⊘ 不可判：找不到内核产物 ${WASM_ARTIFACT}`);
  console.error("    ⇒ **∴ 明说**不可判**✗ ⇒ **∴ 不许**静默通过** ✓（**∴ 先**构建 wasm 内核** ✓）");
  process.exit(3);
}
const size = statSync(WASM_ARTIFACT).size;
const mib = (n) => `${(n / 1048576).toFixed(2)} MiB`;
console.log(`  内核产物：${WASM_ARTIFACT} ⇒ ${size} B（${mib(size)}）｜上限 ${mib(LIMIT_BYTES)}`);
check(
  size <= LIMIT_BYTES,
  `内核产物的体积 ≤ 上限（**${mib(LIMIT_BYTES)}**；**∴ 体积代价按第 591 轮裁定接受，但**不许失控** ✗**）`,
  `实测 ${size} B ＝ ${mib(size)}`
);

check(
  pkgs.includes("yanshi-render"),
  "依赖树里必须确实包含 `yanshi-render`（**∴ 否则**本判据**没测到该测的东西** ✓）",
  pkgs.includes("yanshi-render") ? "有" : "无"
);

const gpuPkgs = pkgs.filter((p) => p === "wgpu" || p.startsWith("wgpu-") || p === "naga");
if (gpuPkgs.length) {
  console.log(`  ℹ️ GPU 家族在树里（**按第 591 轮裁定**允许** ✓）：${gpuPkgs.join("／")}`);
  console.log("     ⇒ **∴ 代价**已写进体积**✗ ⇒ **∴ 上限**仍守住** ✓");
} else {
  console.log("  ℹ️ GPU 家族**不在**树里（**∴ 尚未**接入离线内核** ✓）");
}

console.log("");
if (failed === 0) {
  console.log(`  结论：✓ 内核体积受控（上限 ${mib(LIMIT_BYTES)}）`);
  process.exit(0);
} else {
  console.error(`  结论：✗ 内核体积判据未过（${failed} 条）`);
  process.exit(1);
}
