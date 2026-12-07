#!/usr/bin/env node
//
//   实测 **2.62 s** ✗，`omitted = 720` ✓ ⇒ **≈3.6 ms/次重放** ✓ ⇒ **∴ 它就是"保存慢"的全部** ✓。
//
//   ② **两次导出的重放计数完全相同** ✓（`omitted`／`kept_no_recipe`／`kept_mismatch` ✓）
//   ③ **防作弊** ✓：`omitted > 0` ✓（证明**真的在跑重放** ✓）—— 否则"完全不验证"✗
//
//   ⇒ `kept_mismatch` 增长／`omitted` 归零 ⇒ ③ 红 ✓（且 ② 也可能红 ✓）。
//
//
// 用法：node scripts/tool-export-idempotent.mjs <base-url>

import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) {
  console.error("用法: node scripts/tool-export-idempotent.mjs <base-url>");
  process.exit(2);
}
const failures = [];
const check = (ok, label, detail) => {
  console.log("  " + (ok ? "✓" : "✗") + " " + label + (detail ? "（" + detail + "）" : ""));
  if (!ok) failures.push(label + (detail ? "：" + detail : ""));
};

const doc = "export-idem-" + Date.now().toString(36);
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 512, height: 384 }),
})).json();
if (!created.token) {
  console.error("✗ 前置不成立：建不出文档 ⇒ " + JSON.stringify(created).slice(0, 160));
  process.exit(2);
}
const token = created.token;
const call = async (tool, args) =>
  (await fetch(`${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify(args || {}),
  })).json();

const layer = await call("create_layer", { layer_id: "L1" });
if (layer.ok !== true) {
  console.error("✗ 前置不成立：建不出图层 ⇒ " + JSON.stringify(layer).slice(0, 160));
  process.exit(2);
}
// 画几笔**普通笔刷**（可重放 ✓ ⇒ 会产生 `omitted` ✓）。
for (let i = 0; i < 3; i++) {
  const y = 100 + i * 40;
  const r = await call("brush_stroke", {
    layer_id: "L1", object_id: "e" + i, brush: "100%_Opaque", size: 40,
    color: { r: 10, g: 30, b: 60, a: 255 }, preview: false,
    points: [[80, y, 1], [300, y + 10, 1]],
  });
  if (r.ok !== true) console.error("  ⚠ 前置笔触未成功：" + JSON.stringify(r.context || {}).slice(0, 120));
}
const smudge = await call("brush_stroke", {
  layer_id: "L1", object_id: "es", brush: "oil-03-paint", size: 30,
  color: { r: 20, g: 60, b: 20, a: 255 }, preview: false,
  points: [[100, 120, 1], [260, 140, 1]],
});
if (smudge.ok !== true) console.error("  ⚠ 读画布笔触未成功：" + JSON.stringify(smudge.context || {}).slice(0, 120));

const first = await call("export_project", {});
const second = await call("export_project", {});
if (first.ok !== true || second.ok !== true) {
  console.error("✗ 前置不成立：导出失败 ⇒ " + JSON.stringify(first).slice(0, 160));
  process.exit(2);
}
console.log(`  第一次：bytes=${first.bytes}｜blob_hash=${String(first.blob_hash).slice(0, 22)}…（hash=${String(first.blob_hash).slice(7, 23)}）`);
console.log(`  第二次：bytes=${second.bytes}｜blob_hash=${String(second.blob_hash).slice(0, 22)}…`);
console.log(`  重放计数：omitted=${first.omitted}／${second.omitted}｜kept_no_recipe=${first.kept_no_recipe}／${second.kept_no_recipe}｜kept_mismatch=${first.kept_mismatch}／${second.kept_mismatch}`);
console.log(`  kept_no_recipe 原因：${JSON.stringify(first.kept_no_recipe_reasons)}／${JSON.stringify(second.kept_no_recipe_reasons)}`);

// ① 包字节与内容寻址哈希都必须相同
check(first.bytes === second.bytes, "两次导出的**包字节数**必须相同",
  `${first.bytes} vs ${second.bytes}`);
check(String(first.blob_hash) === String(second.blob_hash),
  "两次导出的**内容寻址哈希**必须相同（内容寻址 ⇒ 字节一致 ✓）",
  `${String(first.blob_hash).slice(7, 23)} vs ${String(second.blob_hash).slice(7, 23)}`);

// ② 重放计数必须稳定
const sameCounts = ["omitted", "kept_no_recipe", "kept_mismatch"].every(
  (k) => Number(first[k]) === Number(second[k]));
check(sameCounts, "两次导出的**重放计数**必须完全相同（记忆化若错用证明 ⇒ 这里会漂移）",
  `omitted ${first.omitted}/${second.omitted}｜kept_no_recipe ${first.kept_no_recipe}/${second.kept_no_recipe}｜kept_mismatch ${first.kept_mismatch}/${second.kept_mismatch}`);

// ③ 防作弊：证明必须真的在跑
check(Number(first.omitted) > 0,
  "必须**真的跑过重放证明**（`omitted > 0`）—— 否则“完全不验证”也能让上面两条通过",
  "omitted=" + first.omitted + "｜原因=" + JSON.stringify(first.kept_no_recipe_reasons));

//   `omitted=2`）从前只能说"装了几张"✗ 说不出"为什么装"✓ ⇒ 分类计数进回执 ✓，
const sumReasons = (r) => Object.values(r || {}).reduce((a, b) => a + Number(b), 0);
check(first.kept_no_recipe_reasons !== undefined,
  "回执必须有 `kept_no_recipe_reasons`（观测契约：没有它，计数说不清「为什么装」）",
  "实测 " + JSON.stringify(first.kept_no_recipe_reasons));
check(sumReasons(first.kept_no_recipe_reasons) === Number(first.kept_no_recipe),
  "恒等式：各原因计数之和 == `kept_no_recipe`（分类与判定共用一份实现 ⇒ 和式对不上就是漏了或错了 ✗）",
  `sum=${sumReasons(first.kept_no_recipe_reasons)} vs kept_no_recipe=${first.kept_no_recipe}`);
//（两类来源各占一位：可重放的 ⇒ `omitted`，读画布的 ⇒ `reads_canvas` ✓）。
check(Number((first.kept_no_recipe_reasons || {}).reads_canvas || 0) >= 1,
  "读画布的笔触必须被分类成 `reads_canvas`（夹具自造 `oil-03-paint` ⇒ 输入能触发 ✓）",
  "实测 " + JSON.stringify(first.kept_no_recipe_reasons));

if ((await call("create_layer", { layer_id: "L2" })).ok !== true) {
  console.error("✗ 前置不成立：第二个图层建不出");
  process.exit(2);
}
const changedStroke = await call("brush_stroke", {
  layer_id: "L2", object_id: "e9", brush: "100%_Opaque", size: 50,
  color: { r: 200, g: 40, b: 200, a: 255 }, preview: false,
  points: [[60, 300, 1], [320, 300, 1]],
});
if (changedStroke.ok !== true) {
  console.error("✗ 前置不成立：改动笔触未成功 ⇒ " + JSON.stringify(changedStroke).slice(0, 160));
  process.exit(2);
}
const third = await call("export_project", {});
check(String(third.blob_hash) !== String(second.blob_hash),
  "**改动之后导出的内容寻址哈希必须改变**（不许把旧包当新包给 ✗ —— 缓存的护栏）",
  `${String(second.blob_hash).slice(7, 23)} → ${String(third.blob_hash).slice(7, 23)}`);

console.log("");
if (failures.length) {
  console.error(`结论：导出不幂等 ✗（${failures.length} 条）`);
  for (const f of failures) console.error("   - " + f);
  process.exit(1);
}
console.log("结论：✓ 导出幂等（字节／哈希／重放计数两次一致），且证明确实在跑（语义边界判据，不写死观测）");
process.exit(0);
