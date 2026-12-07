#!/usr/bin/env node
//
//
//
// 用法：node scripts/tool-criteria-coverage.mjs [base-url]

import { readFileSync, readdirSync } from "node:fs";

const RUNNER = "scripts/run-criteria.sh";

const runner = readFileSync(RUNNER, "utf8");
const enumLine = runner.split("\n").find((line) => line.includes("for script in $(ls"));
if (!enumLine) {
  console.error("❌ 覆盖率守卫无法运行：在 " + RUNNER + " 里找不到枚举行（它改过？）");
  process.exit(1);
}
const globs = [...enumLine.matchAll(/scripts\/([A-Za-z0-9*._-]+\.mjs)/g)].map((m) => m[1]);
if (globs.length < 2) {
  console.error("❌ 覆盖率守卫无法运行：只解析出 " + globs.length + " 个模式（疑解析失败）");
  process.exit(1);
}
const toRegExp = (glob) => new RegExp("^" + glob.replace(/[.+]/g, "\\$&").replace(/\*/g, ".*") + "$");
const patterns = globs.map(toRegExp);
const enumerated = (name) => patterns.some((re) => re.test(name));

const NOT_CRITERIA = [
  "pwa-check-wrangler.mjs",
  "brush-params-doc.mjs",
  "verify-live-showcase.mjs",
  "tool-psd-cost-accounts.mjs",
  "generate-brush-previews.mjs",
  "generate-tool-examples.mjs",
  "make-samples.mjs",
  //   ＋ **∴ 它做什么 ✗**：往构建产物里**写构建戳**（build id／commit／时间 ✓）
  //   ＋ **∴ 为什么没有 `tool-`／`check-` 前缀 ✗**：它是**被调用的工具**✓（`pwa-sync-*` 之后跑 ✓），
  "pwa-stamp.mjs",
  "gen-pwa-preset-library.mjs",
  "gen-pwa-tool-specs.mjs",
  "pwa-sync-wasm.mjs",
  "pwa-sync-viewer.mjs",
  "mediums-sync.mjs",
  // **∴ `cdp-seed-client-render.mjs` ✓**（第 502 轮 ✓）：**它**是浏览器判据的**前置工具**✗**
  //     ⇒ **∴ 只在**键不存在时**设 `yanshi.serverRender="0"`** ✓
  "cdp-seed-client-render.mjs",
  "pwa-wrangler.mjs",
    "serve-web.mjs",
  // **∴ `safe-edit.mjs` ✓**（第 819 轮；**用户指令「**经常犯的错误要造工具**」✓）：
  //   **∴ 它**是**编辑工具**✗（**字面替换 ＋ 四道闸 ＋ 变异检验 ✓）⇒ **∴ 本就不该当判据** ✓
  "safe-edit.mjs",
  "report-accounts.mjs",
  // **∴ `ci-failures.mjs` ✓**（第 246 轮，**接手时造 ✓；**用户指令「反复做的事要造工具」✓）：
  //         ⇒ **∴ 本工具**只是**把人工那一遍**自动化** ✗
  "ci-failures.mjs",
];
const NOT_WIRED = [
  //   **∴ 还没接的具体原因（**不是空话 ✓）✗**：**它需要**一个**可能不存在的工具**✗（`wrangler` ✓）
  //     ⇒ **∴ 在**没装的 CI 上**它**必然失败 ✗** ⇒ **∴ 那时**"判据红"与"环境缺工具"**无法区分 ✓
  "pwa-check-wrangler.mjs",
];
//      自己的头部就写着"与 `wasm-brush-parity.mjs` 的差别只有一个：那边用裸 wasm + C-ABI（门面），

const files = readdirSync("scripts").filter((name) => name.endsWith(".mjs")).sort();
const isEnumerated = files.filter(enumerated);
const isNotCriteria = NOT_CRITERIA.filter((name) => files.includes(name));
const isNotWired = NOT_WIRED.filter((name) => files.includes(name));

console.log("  scripts/*.mjs：共 " + files.length + " 个 ⇒ 被枚举 " + isEnumerated.length +
  "｜生成器 " + isNotCriteria.length + "｜尚未接线 " + isNotWired.length);

const unwired = files.filter(
  (name) => !enumerated(name) && !NOT_CRITERIA.includes(name) && !NOT_WIRED.includes(name)
);
if (unwired.length > 0) {
  console.error("❌ 有 " + unwired.length + " 个判据既没被 run-criteria.sh 枚举、也不在两个清单里");
  console.error("   ⇒ **它会静默地永不运行** ✗（而「CI 全绿」看不出任何异常）：");
  for (const name of unwired) console.error("     - " + name);
  console.error("   ⇒ 修法：接进 run-criteria.sh（可能要为它写一条 case 分支 ✓），");
  console.error("           或加进本文件的清单，并**写明为什么还没接** ✓。");
  process.exit(1);
}

const stale = [...NOT_CRITERIA, ...NOT_WIRED].filter((name) => !files.includes(name));
if (stale.length > 0) {
  console.error("❌ 清单腐化：这些名字在 scripts/ 里已不存在 ⇒ 清单在说已经不成立的话 ✗：");
  for (const name of stale) console.error("     - " + name);
  process.exit(1);
}

console.log("✓ 每个 scripts/*.mjs 都「要么被枚举、要么在清单里」⇒ 判据不会被静默跳过");
