#!/usr/bin/env node
//
//
//
//
// 用法：node scripts/tool-medium-overlap-blends.mjs <base> <doc> <token>
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-medium-overlap-blends.mjs <base> <doc> <token>");
  process.exit(3);
}
const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args),
  });
  return reply.json();
};
const fails = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fails.push(m); console.log(`  ✗ ${m}`); };

const canvas = await call("describe_canvas", {});
const W = canvas?.width ?? 0;
const H = canvas?.height ?? 0;
if (!(W > 0) || !(H > 0)) {
  console.error(`  ⊘ 不可判：拿不到画布尺寸（${JSON.stringify({ W, H })}）`);
  process.exit(3);
}
// 两条笔**横竖交叉**于画布中心；笔宽取短边的 1/4
const cx = W / 2;
const cy = H / 2;
const size = Math.max(6, Math.round(Math.min(W, H) / 4));
const armX = Math.round(W * 0.35);
const armY = Math.round(H * 0.35);
console.log(`  ⊙ 画布 ${W}×${H}｜笔宽 ${size}｜交叉点 (${cx}, ${cy})`);

await call("create_layer", { layer_id: "L", name: "L" });
const RED = [200, 40, 40];
const BLUE = [40, 40, 200];
const a = await call("medium_stroke", {
  layer_id: "L", medium: "oil", load: 0.8, size, color: RED,
  points: [[cx - armX, cy, 1], [cx + armX, cy, 1]],
});
const b = await call("medium_stroke", {
  layer_id: "L", medium: "oil", load: 0.8, size, color: BLUE,
  points: [[cx, cy - armY, 1], [cx, cy + armY, 1]],
});
if (a?.ok !== true || b?.ok !== true) {
  console.error(`  ⊘ 不可判：medium_stroke 失败（${JSON.stringify((a?.context || b?.context || {}).detail || "").slice(0, 120)}）`);
  process.exit(3);
}
const sampled = await call("sample_colors", { points: [[cx, cy], [cx - armX * 0.6, cy], [cx, cy - armY * 0.6]] });
const px = (sampled?.samples || []).map((z) => (z?.rgba || [0, 0, 0, 0]).slice(0, 3));
if (px.length !== 3 || px.some((p) => p.every((c) => c === 255))) {
  console.error(`  ⊘ 不可判：拿不到三处采样（${JSON.stringify(px)}）`);
  process.exit(3);
}
const [overlap, onlyRed, onlyBlue] = px;
const hex = (p) => "#" + p.map((c) => c.toString(16).padStart(2, "0")).join("");
console.log(`  ⊙ 只有红 ${hex(onlyRed)}｜只有蓝 ${hex(onlyBlue)}｜重叠 ${hex(overlap)}`);

// ① 重叠处不等于任何一笔单独的颜色
const same = (x, y) => x.every((c, i) => Math.abs(c - y[i]) <= 2);
if (same(overlap, onlyBlue)) bad(`① 重叠处 == 纯蓝 ⇒ **后一笔完全覆盖，没有混色** ✗`);
else if (same(overlap, onlyRed)) bad(`① 重叠处 == 纯红 ⇒ **前一笔赢了，没有混色** ✗`);
else ok(`① 重叠处 **既不等于纯红也不等于纯蓝** ⇒ 两笔都贡献了 ✓`);

const gMin = Math.min(onlyRed[1], onlyBlue[1]);
if (overlap[1] <= gMin + 2) ok(`② 重叠处 G=${overlap[1]} ≤ 两笔较小者 ${gMin}+2 ⇒ **两笔都压了 G** ✓`);
else bad(`② 重叠处 G=${overlap[1]} > ${gMin}+2 ⇒ 不像混合（混合应更暗）`);

//     （**多一条错的断言**比**少一条**更糟 —— 它会**假红**）
if (fails.length > 0) { console.log(`\n  ✗ ${fails.length} 处不符（重叠混色）`); process.exit(1); }
console.log("\n  ✓ 两笔重叠处是**混合色**，不是覆盖");
