// ⇒ 本判据下面仍按 `analyze_region` 调 ✗ **是错的** ✓ —— 但**不能只改工具名** ✗：
// `gradient_fill` 是**会画画**的工具 ✓ ⇒ 连调三次就画三次 ✗ ⇒ "不改画面就问 ΔE"这条路**目前不存在** ✓。
// ⇒ **要修的是产品侧的能力位置**（或另加一个只读的比较工具 ✓），属产品决策 ✓ ⇒ 先挂已知红 ✓。
// 原说明（保留以见历史）：`analyze_region` 加 `compare_with_reference` 后，
// AI 才从"只知道画面是什么"变成"知道离参考图差多少"。
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-reference-delta-e.mjs <base-url>"); process.exit(2); }
const call = async (doc, token, tool, args) => {
  const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}) });
  return await r.json();
};
const doc = "refde_" + Date.now().toString(36);
const token = (await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 160, height: 120 }) })).json()).token;
const region = { x: 0, y: 0, w: 160, h: 120 };
const failures = [];

// ① 没设参考图
const before = await call(doc, token, "analyze_region", { region, compare_with_reference: true });
const cmp0 = before && before.comparison_with_reference;
console.log("  【第一次调用完整返回】" + String(JSON.stringify(before)).slice(0, 500));
console.log("  没参考图 ⇒ " + String(JSON.stringify(cmp0)).slice(0, 150));
if (!cmp0 || cmp0.ok !== false) failures.push("没有参考图时没有明确作答 ⇒ 可能是静默给了一个值");
if (cmp0 === undefined) console.log("  【原始返回】" + String(JSON.stringify(before)).slice(0, 400));

// 画几笔并把它设为参考图
for (let i = 0; i < 4; i++) {
  await call(doc, token, "brush_stroke", { layer_id: "layer_default", brush: "100%_Opaque",
    points: [[20 + i * 30, 30, 0.9], [40 + i * 30, 90, 0.9]], size: 14,
    color: { r: 200, g: 80, b: 40, a: 255 } });
}
const rendered = await call(doc, token, "render_region", { region, include_image: true, max_px: 1_000_000 });
const blobUrl = JSON.stringify(rendered || "");
  const hashMatch = blobUrl.match(/(sha256:[0-9a-f]{64})/) || blobUrl.match(/([0-9a-f]{64})/);
console.log("  render_region 的 blob=" + (hashMatch ? hashMatch[1].slice(0, 12) + "…" : "（没找到 64 位哈希）"));
if (!hashMatch) failures.push("从 render_region 拿不到 blob 哈希 ⇒ 判据无法继续（先看它的返回形状）");
else {
  const set = await call(doc, token, "set_reference", { blob_hash: hashMatch[1] });
  console.log("  set_reference ⇒ " + String(JSON.stringify(set)).slice(0, 120));
  if (set && set.ok === false) failures.push("set_reference 失败：" + String(JSON.stringify(set)).slice(0, 140));

  const same = await call(doc, token, "analyze_region", { region, compare_with_reference: true });
  const cmp1 = same && same.comparison_with_reference;
  console.log("  自比 ⇒ " + String(JSON.stringify(cmp1)).slice(0, 170));
  if (!cmp1 || cmp1.ok !== true) failures.push("设了参考图后仍没有 ok:true 的比较结果");
  else if (!(cmp1.delta_e_mean < 1.0)) failures.push(`同一画面自比的 ΔE 均值应 ≈ 0，实为 ${cmp1.delta_e_mean}`);

  await call(doc, token, "fill_region", { layer_id: "layer_default",
    shape: { type: "rect", x: 0, y: 0, w: 160, h: 120 },
    color: { r: 20, g: 140, b: 200, a: 255 } });
  const changed = await call(doc, token, "analyze_region", { region, compare_with_reference: true });
  const cmp2 = changed && changed.comparison_with_reference;
  console.log("  改画面后 ⇒ " + String(JSON.stringify(cmp2)).slice(0, 170));
  if (!cmp2 || cmp2.ok !== true) failures.push("改变画面后没有拿到比较结果");
  else if (!(cmp2.delta_e_mean > 5.0)) failures.push(`改变画面后 ΔE 均值应明显 > 5，实为 ${cmp2.delta_e_mean}`);
}

if (failures.length) { console.log("  ✗ 参考图色差不合格："); for (const f of failures) console.log("     - " + f); process.exit(1); }
console.log("  ✓ 参考图色差：缺参考图时明确作答、自比≈0、改画面后明显增大");
process.exit(0);
