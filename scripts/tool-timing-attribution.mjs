#!/usr/bin/env node
//
//   `render_document_preview` 或 `thumbnail` ✓）。而 `timings.rs` 的 `Phase::Preview`
//   此前**只在写入路径**（`finish_mutation` ⇒ `run_pending_jobs`）被填 ✗
//     `preview_ms=0.0` ✗｜`render_ms=0.0`｜`raster_ms=0.0`｜`png_ms=0.0`
//
//
//
//
// 用法：node scripts/tool-timing-attribution.mjs <base-url>

import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-timing-attribution.mjs <base-url>");
  process.exit(2);
}

const failures = [];
function check(ok, label, detail) {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
}

async function post(path, body) {
  const response = await fetch(base + path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body || {}),
  });
  return response.json();
}

const stamp = Date.now().toString(36);

{
  const warm = "timing-warm-" + stamp;
  const created = await post("/api/documents", { doc_id: warm, width: 64, height: 64 });
  if (!created.token) {
    console.error("✗ 前置不成立：拿不到 token ⇒ 判据无法运行（不是通过）");
    process.exit(2);
  }
  await post("/api/tools/get_document?doc=" + encodeURIComponent(warm) + "&token=" + created.token, {});
}

const doc = "timing-attribution-" + stamp;
const created = await post("/api/documents", { doc_id: doc, width: 3840, height: 2160 });
if (!created.token) {
  console.error("✗ 前置不成立：4K 文档建不出来 ⇒ " + JSON.stringify(created).slice(0, 160));
  process.exit(2);
}
const started = Date.now();
const value = await post(
  "/api/tools/get_document?doc=" + encodeURIComponent(doc) + "&token=" + created.token,
  {},
);
const wall = Date.now() - started;
if (!value.ok) {
  console.error("✗ 前置不成立：get_document 失败 ⇒ " + JSON.stringify(value).slice(0, 160));
  process.exit(2);
}
const timings = value.timings || {};
const total = Number(timings.total_ms);
const other = Number(timings.other_ms);
const preview = Number(timings.preview_ms);
if (!Number.isFinite(total) || !Number.isFinite(other) || !Number.isFinite(preview)) {
  console.error("✗ 前置不成立：响应里没有分段计时 ⇒ " + JSON.stringify(timings).slice(0, 160));
  process.exit(2);
}

console.log(`  4K 首次 get_document：端到端 ${wall} ms｜total_ms ${total}｜preview_ms ${preview}｜other_ms ${other}`);
console.log(
  "  各相：" +
  Object.keys(timings).sort().map((k) => k.replace("_ms", "") + "=" + timings[k]).join(" "),
);

check(preview > 0, "读路径的预览渲染被计时（preview_ms > 0）", "preview_ms=" + preview);

if (total >= 50) {
  const share = (other / total) * 100;
  check(
    share <= 10,
    "残差没有吞掉成本（other_ms ≤ 10% × total_ms）",
    "other_ms/total_ms = " + share.toFixed(3) + "%",
  );
} else {
  console.log(
    `  ⊘ total_ms=${total} < 50 ms ⇒ 这条太快，占比判据不适用（不判 ⇒ 也不假装通过）`,
  );
  if (total > 0 && other >= total) {
    check(false, "总时长很小但残差就是全部 ⇒ 那段工作没被测量", "other=" + other + " total=" + total);
  }
}

console.log("");
if (failures.length) {
  console.error(`结论：计时归属不合格 ✗（${failures.length} 条）⇒ 有成本没被测量`);
  for (const item of failures) console.error("   - " + item);
  process.exit(1);
}
console.log("结论：✓ 读路径的预览渲染被计入 preview，且残差没有吞掉成本");
process.exit(0);
