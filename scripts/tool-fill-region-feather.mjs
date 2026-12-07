#!/usr/bin/env node
//
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-fill-region-feather.mjs <base-url> [docId]"); process.exit(2); }
const mk = async (docId) => {
  const created = await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: docId, width: 300, height: 200 }),
  })).json();
  if (!created.token) { console.error("判据自身前提不成立：拿不到 token（不是产品问题）"); process.exit(3); }
  return created.token;
};
const call = (docId, token) => async (tool, args) =>
  (await fetch(`${base}/api/tools?doc=${docId}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }),
  })).json();
const px = (docId, token) => async (x, y) => {
  const raw = await call(docId, token)("render_region", { region: { x, y, w: 1, h: 1 }, raw: true, max_px: 1000 });
  if (!raw.ok || !raw.raw_url) return null;
  const buf = Buffer.from(await (await fetch(base + raw.raw_url)).arrayBuffer());
  console.log(`  px 请求 (${x},${y}) ⇒ 返回 ${buf.length} 字节 = ${buf.length / 4} 像素 ⇒ 首像素 [${buf[0]},${buf[1]},${buf[2]},${buf[3]}]`);
  return [buf[0], buf[1], buf[2], buf[3]];
};
const failures = [];
const RECT = { x: 100, y: 60, w: 100, h: 80 };
const draw = async (docId, feather) => {
  const token = await mk(docId);
  await call(docId, token)("create_layer", { layer_id: "layer_default", name: "l" });
  const args = { layer_id: "layer_default", shape: { type: "rect", ...RECT }, color: { r: 220, g: 40, b: 40, a: 255 }, opacity: 1.0 };
  if (feather !== undefined) args.feather = feather;
  const done = await call(docId, token)("fill_region", args);
  if (done.ok !== true) { failures.push(`fill_region 失败（feather=${feather}）⇒ ${String((done.context || {}).detail || "").slice(0, 80)}`); }
  return { token, read: px(docId, token) };
};
const alpha = (v) => (v ? v[3] : null);
const same = (v, r, g, b) => Array.isArray(v) && v[0] === r && v[1] === g && v[2] === b;
const isFill = (v) => same(v, 220, 40, 40);
const isBg = (v) => same(v, 255, 255, 255);

const plain = await draw("fth_plain");
const plainIn = alpha(await plain.read(150, 100));          // 中心 ✓
const plainOut = alpha(await plain.read(97, 100));          // 左边之外 3 像素 ✓
if (plainIn !== 255) failures.push(`不羽化时中心应为满覆盖 255 ⇒ 实测 ${plainIn}`);
if (!isBg(await plain.read(97, 100)))
  failures.push(`不羽化时形状之外应为底色（白）⇒ 实测 ${JSON.stringify(await plain.read(97, 100))}`);

const feathered = await draw("fth_soft", 20);
const softOutRaw = await feathered.read(94, 100);   // 左边**之外** 6 像素 ✓
if (!softOutRaw) failures.push("羽化后取不到外侧像素 ⇒ 判据无法运行（不是通过）");
else if (isFill(softOutRaw)) failures.push(`羽化后形状之外仍是填充色 ⇒ 没有渐变 ✗ 实测 ${JSON.stringify(softOutRaw)}`);
else if (isBg(softOutRaw)) failures.push(`羽化后形状之外仍是底色 ⇒ 只向内淡出 ✗ 实测 ${JSON.stringify(softOutRaw)}`);
const softFar = alpha(await feathered.read(40, 100));        // 离边 60 > 40 ✓
const softDeep = alpha(await feathered.read(150, 100));      // 中心离边 ≥ 40 ✓
if (!isBg(await feathered.read(40, 100)))
  failures.push(`远处置信应为底色（离边 60 > 2×20）⇒ 实测 ${JSON.stringify(await feathered.read(40, 100))}`);
if (softDeep === null || softDeep < 230) failures.push(`深内部应接近满覆盖 ⇒ 实测 ${softDeep}`);

const again = await draw("fth_plain2");
if (plainIn !== alpha(await again.read(150, 100)) || plainOut !== alpha(await again.read(97, 100))) {
  failures.push("不传 feather 的两次渲染不一致 ⇒ 判据或渲染不稳定 ✗");
}

if (failures.length) {
  console.error("❌ 羽化不合格：");
  for (const f of failures) console.error(`   - ${f}`);
  process.exit(1);
}
console.log(`  ④ 不羽化：内 ${plainIn} / 外 ${plainOut}（阶跃 ✓）｜羽化 20：外侧 ${JSON.stringify(softOutRaw)}（中间值 ✓）/ 远处 ${softFar}（底色 ✓）/ 深处 ${softDeep}（满 ✓）`);
console.log("  ✓ 羽化三侧 + 缺省惰性 全部合格");
