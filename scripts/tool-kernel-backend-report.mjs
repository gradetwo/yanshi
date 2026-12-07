#!/usr/bin/env node
// **★ 浏览器内核必须**如实上报后端**：`render_backend` ＋ `webgpu_used_by_kernel` ＋ 原因 ✗ ★**
//
//   **「**CPU 是真值，GPU 是可选加速**；**不许假装用了 GPU**；**不许静默降级**；
//     **`render_backend` 必须报**实际**后端**」 ✓
//     **`navigator`／`gpu`／`backend`** ✓
//
//   **∴ ①** **内核导出 `backend_report_json`** ✓
//   **∴ ②** **报告里**如实**写 `"render_backend": "cpu"`** ✓
//
//   **∴ 甲**：**把 `render_backend` 改成 `"gpu"`（**假装 ✓）⇒ **∴ ② 必红** ✓
//
// 用法：node scripts/tool-kernel-backend-report.mjs
import { readFileSync } from "node:fs";

const SRC = "crates/yanshi-wasm/src/lib.rs";
const source = readFileSync(SRC, "utf8");

let failed = 0;
const check = (ok, name, detail) => {
  if (ok) {
    console.log(`  ✓ ${name}（${detail}）`);
  } else {
    console.error(`  ✗ ${name}（${detail}）`);
    failed += 1;
  }
};

const fnIdx = source.indexOf("pub fn backend_report_json(&self) -> String {");
const body = fnIdx === -1 ? "" : source.slice(fnIdx, fnIdx + 1600);

check(fnIdx !== -1, "内核必须导出 `backend_report_json`（**∴ 否则**无从校验「不许假装」 ✓）",
  fnIdx === -1 ? "找不到" : "已找到");

check(/"render_backend"\s*:\s*"cpu"/.test(body),
  "`render_backend` 必须**如实**写 `\"cpu\"`（**∴ 内核尚未接 WebGPU ⇒ 报 cpu 才对** ✓）",
  /"render_backend"\s*:\s*"cpu"/.test(body) ? "是 cpu" : "不是 cpu（**∴ 可能在假装** ✗）");

check(/"webgpu_in_page"/.test(body) && /"webgpu_used_by_kernel"/.test(body),
  "`webgpu_in_page`（**浏览器能力**）与 `webgpu_used_by_kernel`（**我们的行为**）必须**分开**",
  /"webgpu_in_page"/.test(body) && /"webgpu_used_by_kernel"/.test(body) ? "两者都在" : "缺一个");

check(/"webgpu_used_by_kernel"\s*:\s*false/.test(body),
  "`webgpu_used_by_kernel` 必须**恒 `false`**（**∴ 内核现在**就是 CPU** ✓）",
  /"webgpu_used_by_kernel"\s*:\s*false/.test(body) ? "是 false" : "不是 false");

check(/"webgpu_unused_reason"/.test(body),
  "必须给出 `webgpu_unused_reason`（**∴ 不许**含糊其辞 ✓）",
  /"webgpu_unused_reason"/.test(body) ? "已给出" : "缺失");

const hasThree =
  /navigator_gpu_absent/.test(body)
  && /kernel_built_without_gpu_feature/.test(body)
  && /gpu_exported_but_frontend_does_not_call_it_yet/.test(body);
check(hasThree,
  "webgpu_unused_reason 必须区分三种情形（**无 navigator.gpu／无 gpu feature／导出了但前端没调**）",
  hasThree ? "三情形都在" : "情形不全");

const readsCfg = /cfg!\(feature = "gpu"\)/.test(body);
check(readsCfg,
  '三情形判定必须真的读 cfg!(feature = "gpu")（**∴ 而不是**写死的字符串 ✓）',
  readsCfg ? "读了 cfg!" : "没读 cfg!");


console.log("");
if (failed === 0) {
  console.log("  结论：✓ 内核如实上报后端（**render_backend ＝ cpu；**能力与行为分开** ✓）");
  process.exit(0);
} else {
  console.error(`  结论：✗ 内核后端上报不达标（${failed} 条）`);
  process.exit(1);
}
