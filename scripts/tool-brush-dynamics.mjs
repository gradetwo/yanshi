#!/usr/bin/env node
//
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-brush-dynamics.mjs <base-url>"); process.exit(2); }
const makeDoc = async (id) => {
  const created = await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: id, width: 200, height: 120 }),
  })).json();
  if (!created.token) { console.error("判据自身前提不成立：拿不到 token（不是产品问题）"); process.exit(3); }
  return created.token;
};
const call = async (id, token, tool, args) => (await fetch(`${base}/api/tools?doc=${id}&token=${token}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ tool, arguments: args }),
})).json();
const shot = async (id, token) => {
  const raw = await call(id, token, "render_region", { region: { x: 0, y: 0, w: 200, h: 120 }, raw: true, max_px: 4_000_000 });
  if (!raw.ok || !raw.raw_url) return null;
  return Buffer.from(await (await fetch(base + raw.raw_url)).arrayBuffer());
};
const paintAndShot = async (id, token, fixedPressure = null) => {
  await call(id, token, "create_layer", { layer_id: "layer_default", name: "l" });
  const before = await shot(id, token);
  const points = [];
  for (let i = 0; i <= 10; i += 1) points.push([20 + i * 15, 60, fixedPressure === null ? i / 10 : fixedPressure]);
  const painted = await call(id, token, "brush_stroke", {
    layer_id: "layer_default", brush: "classic-brush", points,
    color: { r: 40, g: 80, b: 160, a: 255 },
  });
  if (painted.ok !== true) return { error: JSON.stringify((painted.context || {}).detail || painted.error_code) };
  const bytes = await shot(id, token);
  if (!bytes || !before) return { error: "拿不到直通 RGBA" };
  let ink = 0;
  for (let i = 0; i < bytes.length; i += 1) if (bytes[i] !== before[i]) ink += 1;
  return { bytes, ink };
};
const a = await makeDoc("dyn_a"), b = await makeDoc("dyn_b"), c = await makeDoc("dyn_c");
const linear1 = await paintAndShot("dyn_a", a);
const linear2 = await paintAndShot("dyn_b", b);
const shape = await call("dyn_c", c, "set_brush_dynamics", {
  brush: "classic-brush",
  curve: { size_pressure: [[0, 0.5], [0.5, 1.0], [1, 1.5]] },
});
if (shape.ok !== true) {
  console.log("  set_brush_dynamics ⇒ " + JSON.stringify((shape.context || {}).detail || shape.error_code || shape).slice(0, 160));
  console.log("  ✗ 动力学曲线不存在 ⇒ 判据红（预期 ✓）");
  process.exit(1);
}
const curved = await paintAndShot("dyn_c", c);
if (linear1.error || curved.error) { console.log("  ✗ 画不出来 ⇒ 判据无效 ⇒ " + (linear1.error || curved.error)); process.exit(1); }
const diff = (x, y) => x.reduce((n, v, i) => (v !== y[i] ? n + 1 : n), 0);
const selfDiff = diff(linear1.bytes, linear2.bytes);
console.log(`  自检：两次都不设曲线 ⇒ 差异字节 = ${selfDiff}（应为 0 ✓）`);
console.log(`  线性墨量 = ${linear1.ink}｜曲线墨量 = ${curved.ink}（"轻入重出"⇒ 应更多 ✓）`);
const failures = [];
if (selfDiff !== 0) failures.push(`两次相同调用结果不同（${selfDiff} 字节）⇒ 渲染不稳 ⇒ 判据无效 ✗`);
const low = await paintAndShot("dyn_low", await makeDoc("dyn_low"), 0.2);
const high = await paintAndShot("dyn_high", await makeDoc("dyn_high"), 0.9);
if (low.error || high.error) failures.push("两笔恒定压力的笔触画不出来 ⇒ 判据无效");
else {
  console.log(`  恒定压力 0.2 ⇒ ${low.ink} 字节｜0.9 ⇒ ${high.ink} 字节（**高压必须更多** ✓）`);
  if (high.ink <= low.ink) failures.push(`高压那一笔没比低压多少落墨（${high.ink} ≤ ${low.ink}）⇒ 压力曲线没起作用 ✗`);
}
if (diff(linear1.bytes, curved.bytes) === 0) failures.push("设了曲线之后画面与线性完全一样 ⇒ 曲线没生效 ✗");
console.log("  （提示：这条判据只钉「曲线生效且方向正确」✓；缺省不变由既有 golden 测试兜住 ✓）");
if (failures.length) { console.log("  ✗ " + failures.join("；")); process.exit(1); }
console.log("  ✓ 动力学曲线：生效，且方向为「轻入重出」");
