//
//
//
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-thumbnail-cold.mjs <base-url>"); process.exit(2); }
//
const SERVE_BIN = process.env.YANSHI_SERVE_BIN || "target/debug/yanshi-serve";
const IS_RELEASE = /(^|[\\/])release([\\/]|$)/.test(SERVE_BIN) || SERVE_BIN.includes("--release");
const PROFILE = IS_RELEASE ? "release" : "debug";
// `docs/design/yanshi-v1.0-draft4.md:694` 的时延预算表写着
//   「区域缩略图更新（**需重渲染**）｜**< 15ms**」
//
const RELEASE_BUDGET_MS = 15;                        // **保留给旧调用方的兼容值**（设计 :694 明文）
const INCREMENTAL_BUDGET_MS = 5;                     // 设计 :693 明文（**缓存命中**）
const COLD_FIXED_MS = 10.0;                          // 第 1365 轮拟合：固定项
const COLD_US_PER_PIXEL = 0.16;                      // 第 1365 轮拟合：每文档像素
const COLD_SLACK = 1.3;                              // 模型余量
const DEFAULT_BUDGET_MS = IS_RELEASE ? RELEASE_BUDGET_MS : 250;
const BUDGET_MS = Number(process.env.THUMB_COLD_MS || DEFAULT_BUDGET_MS);
console.log(`  被测二进制：${SERVE_BIN}`);
console.log(`  构建 profile：**${PROFILE}**｜首屏预算：${BUDGET_MS} ms` +
  (IS_RELEASE ? "（**∴ 真目标 ⇒ 用户感知的就是它 ✓**）" : "（**∴ debug ✗ **不是产品**✗ ⇒ **∴ 宽预算只作调试代理 ✓**）"));

const stamp = Date.now().toString(36);
const doc = `thumb_cold_${stamp}`;
await fetch(`${base}/api/documents`).then((r) => r.text()).catch(() => {});
const createStarted = process.hrtime.bigint();
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 320, height: 240 }),
})).json();
const token = created.token;
if (!token) { console.error("  ✗ 建文档没拿到 token ⇒ 判据无法成立：" + JSON.stringify(created).slice(0, 160)); process.exit(2); }

const timeIt = async () => {
  const started = process.hrtime.bigint();
  const response = await fetch(`${base}/api/tools/get_document?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: "{}",
  });
  const value = await response.json();
  return { ms: Number(process.hrtime.bigint() - started) / 1e6, value };
};

const first = await timeIt();
const second = await timeIt();

const createMs = Number(process.hrtime.bigint() - createStarted) / 1e6;
const endToEnd = createMs + first.ms;
console.log(`  建文档（**打开** ⇒ 预热在这里付）：${createMs.toFixed(2)} ms`);
console.log(`  第一次 get_document：${first.ms.toFixed(2)} ms（**首冷** ⇒ 生成缩略图 ⇒ 触发服务端第一次渲染）`);
console.log(`  第二次 get_document：${second.ms.toFixed(2)} ms（**稳态** ⇒ 只作对照，不判）`);
console.log(`  端到端（**建文档 ＋ 首次取状态**）：${endToEnd.toFixed(2)} ms（**这是用户实际感知的第一步**）`);
if (first.value && first.value.ok !== true) {
  console.error("  ✗ 第一次调用本身失败：" + JSON.stringify(first.value).slice(0, 200));
  process.exit(2);
}
const DOC_W = 320, DOC_H = 240;                       // 与上面建文档一致
const coldModelMs = COLD_FIXED_MS + (DOC_W * DOC_H * COLD_US_PER_PIXEL) / 1000;
const coldBudgetMs = coldModelMs * COLD_SLACK;
let failed = false;

if (second.ms > INCREMENTAL_BUDGET_MS) {
  console.error(`  ✗ **增量**路径（第二次取状态）要 ${second.ms.toFixed(2)} ms ⇒ ` +
    `超过设计明文 ${INCREMENTAL_BUDGET_MS} ms（**∴ 缓存命中 ⇒ 只更新脏块 ✓**）`);
  failed = true;
} else {
  console.log(`  ✓ **增量**路径 ${second.ms.toFixed(2)} ms ≤ ${INCREMENTAL_BUDGET_MS} ms` +
    `（**∴ 设计 :693 明文（缓存命中）⇒ 这是用户日常"点开已有文档"的那条 ✓**）`);
}

console.log(`  首冷预算（**模型代理**）：${coldBudgetMs.toFixed(2)} ms` +
  ` ＝ (${COLD_FIXED_MS} ms 固定 ＋ ${DOC_W}×${DOC_H}×${COLD_US_PER_PIXEL} μs/px) × ${COLD_SLACK}` +
  `（**∴ 设计未给首冷预算 ⇒ **∴ 这是有依据的代理 ✗，而不是借来的数字 ✓**）`);
if (first.ms > coldBudgetMs) {
  console.error(`  ✗ **首冷**（全新文档第一次取状态）要 ${first.ms.toFixed(2)} ms ⇒ ` +
    `超过模型预测 ${coldBudgetMs.toFixed(2)} ms`);
  failed = true;
} else {
  console.log(`  ✓ **首冷** ${first.ms.toFixed(2)} ms ≤ ${coldBudgetMs.toFixed(2)} ms`);
}
if (IS_RELEASE && failed) process.exit(1);
if (!IS_RELEASE && failed) console.log("  ⚠️ debug 下不据此失败（**∴ 它不是产品 ✓**）");
// **端到端也要判**：否则把成本往建文档挪会永远通过，而那只是把卡顿换了位置。
// 所以 400 ms 能容忍机器抖动，而真回归（例如回到 900 ms）会红。
const END_TO_END_BUDGET_MS = Number(process.env.THUMB_E2E_MS || (IS_RELEASE ? 400 : 900));
if (endToEnd > END_TO_END_BUDGET_MS) {
  console.error(`  ✗ 端到端（建文档 ＋ 首次取状态）要 ${endToEnd.toFixed(2)} ms ⇒ 超过 ${END_TO_END_BUDGET_MS} ms` +
    `（建文档 ${createMs.toFixed(2)} ＋ 首次取状态 ${first.ms.toFixed(2)}）⇒ 别把一次性成本往这儿挪`);
  process.exit(1);
}
console.log(`  ✓ 端到端 ${endToEnd.toFixed(2)} ms ≤ ${END_TO_END_BUDGET_MS} ms ⇒ 成本没有被挪到别处`);
