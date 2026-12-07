#!/usr/bin/env node
//
//   `export_png(layer_id, region, path)` 的 SHA256 在三个变体上**始终相同**
//
// 三条断言：
//
// 用法：node scripts/tool-smudge-deposit.mjs <server-base> <doc-id> <token>
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-smudge-deposit.mjs <base> <doc> <token>");
  process.exit(3);
}
const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args),
  });
  return { status: reply.status, body: await reply.json() };
};
const BLOCK = [[10, 10], [54, 10], [54, 54], [10, 54]];
const SMUDGE = [[28, 32], [38, 32], [48, 32]];
const REGION = { x: 0, y: 0, w: 64, h: 64 };
const bright = async () => {
  const r = await call("analyze_region", { region: REGION });
  const v = r.body?.avg_brightness;
  if (typeof v !== "number") { console.log(`  ✗ analyze_region 没给 avg_brightness`); process.exit(3); }
  return v;
};
const variant = async (layer, deposit) => {
  await call("create_layer", { layer_id: layer, name: layer });
  const painted = await call("brush_stroke", {
    layer_id: layer, brush: "100%_Opaque", color: { r: 30, g: 30, b: 40, a: 255 },
    points: BLOCK.map(([x, y]) => [x, y, 1]), preview: false,
  });
  if (painted.body?.ok !== true) { console.log(`  ✗ ${layer}: brush_stroke 失败`); process.exit(1); }
  const before = await bright();
  const args = { layer_id: layer, points: SMUDGE, size: 16, smudge_length: 6, hardness: 0.4 };
  if (deposit !== null) args.deposit = deposit;
  const smudged = await call("smudge", args);
  if (smudged.body?.ok !== true) {
    console.log(`  ✗ ${layer}: smudge 失败 ${JSON.stringify(smudged.body).slice(0, 180)}`);
    process.exit(1);
  }
  const after = await bright();
  await call("delete_layer", { layer_id: layer });
  return { before, after };
};
const omitted = await variant("dep_omitted", null);
const zero = await variant("dep_zero", 0);
const some = await variant("dep_some", 0.6);
const mid = await variant("dep_mid", 0.3);
let bad = 0;
const check = (ok, why) => { console.log(`  ${ok ? "✓" : "✗"} ${why}`); if (!ok) bad += 1; };
const same = (a, b) => Math.abs(a - b) < 1e-9;
check(same(omitted.after, zero.after),
  `不给 deposit 与给 0 涂后亮度相同（${omitted.after} vs ${zero.after}）`);
check(!same(omitted.after, some.after),
  `deposit=0.6 改变了涂后亮度（${omitted.after} vs ${some.after}）`);
//   ⇒ **∴ 现在断**单调**✗**：**`omitted > 0.3 > 0.6` 的亮度必须**严格递减**✗**
const mono = omitted.after > mid.after && mid.after > some.after;
check(
  mono,
  `越大的 deposit 越暗（${omitted.after.toFixed(6)} > ${mid.after.toFixed(6)} > ${some.after.toFixed(6)}）`,
);
if (bad) { console.log(`  ✗ 低沉积涂抹有 ${bad} 处不满足`); process.exit(1); }
console.log("  ✓ 低沉积涂抹：缺省路径不变、deposit>0 生效且方向正确（更暗）");
