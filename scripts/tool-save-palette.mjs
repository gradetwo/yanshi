#!/usr/bin/env node
const base = process.argv[2];
const docId = process.argv[3] || "pal1";
if (!base) { console.error("用法: node scripts/tool-save-palette.mjs <base-url> [docId]"); process.exit(2); }
const created = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: docId, width: 120, height: 90 }),
})).json();
const token = created.token;
if (!token) { console.error("判据自身前提不成立：拿不到 token（不是产品问题）"); process.exit(3); }
const call = async (tool, args) => (await fetch(`${base}/api/tools?doc=${docId}&token=${token}`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ tool, arguments: args }),
})).json();
const colors = [
  { r: 32, g: 64, b: 160, a: 255 },
  { r: 240, g: 224, b: 192, a: 255 },
  { r: 200, g: 80, b: 40, a: 128 },
];
const name = "judge_roundtrip.gpl";
const saved = await call("save_palette", { name, colors });
if (saved.ok !== true) {
  console.log("  save_palette ⇒ " + JSON.stringify((saved.context || {}).detail || saved.error_code || saved).slice(0, 160));
  console.log("  ✗ 存不下来 ⇒ 判据红（预期 ✓ —— 这个工具还不存在 ✓）");
  process.exit(1);
}
console.log("  save_palette ok ✓｜" + JSON.stringify(saved).slice(0, 140));
const read = await call("list_palette_colors", { palette: name });
const back = read.colors || (read.data || {}).colors || [];
console.log("  取回：" + JSON.stringify(back).slice(0, 160));
const failures = [];
if (read.ok !== true) failures.push("取回失败 ⇒ " + JSON.stringify((read.context || {}).detail || read.error_code));
else if (back.length !== colors.length) failures.push(`取回 ${back.length} 项 ≠ 存入 ${colors.length} 项`);
else {
  const near = (a, b) => Math.abs((a ?? 0) - (b ?? 0)) <= 1;
  for (let i = 0; i < colors.length; i += 1) {
    const got = back[i] || {};
    if (!near(got.r, colors[i].r) || !near(got.g, colors[i].g) || !near(got.b, colors[i].b)) {
      failures.push(`第 ${i} 项 RGB 不一致：存入 ${JSON.stringify(colors[i])} / 取回 ${JSON.stringify(got)}`);
    }
    if (got.a !== undefined && !near(got.a, colors[i].a)) {
      failures.push(`第 ${i} 项 alpha 被改了却没说明：存入 ${colors[i].a} / 取回 ${got.a}`);
    }
  }
  console.log("  说明：`.gpl` 与 open-color 的 `.json` 都是 **RGB-only** ⇒ alpha 不参与往返（判据不要求它 ✓）");
}
const again = await call("save_palette", { name, colors: colors.slice(0, 1) });
if (again.ok !== true) failures.push("同名再存一次失败 ⇒ 应当覆盖而不是报错");
else {
  const reread = await call("list_palette_colors", { palette: name });
  const now = reread.colors || (reread.data || {}).colors || [];
  if (now.length !== 1) failures.push(`同名覆盖后应只剩 1 项，实际 ${now.length} 项`);
}
if (failures.length) { console.log("  ✗ " + failures.join("；")); process.exit(1); }
console.log("  ✓ save_palette：存⇒取往返一致，且同名可覆盖");
