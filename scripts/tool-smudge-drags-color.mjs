#!/usr/bin/env node
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-smudge-drags-color.mjs <base> <doc> <token>");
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
  console.error(`  ⊘ 不可判：拿不到画布尺寸`);
  process.exit(3);
}
const cx = W / 2;
const cy = H / 2;
const thin = Math.max(6, Math.round(H / 8));
const armX = Math.round(W * 0.35);

const x0 = cx - armX * 0.6;
const redEnd = x0 + armX * 0.3;
const blueEnd = cx + armX * 0.8;
const redSize = thin * 2;
const back = thin / 4;
if (!(armX * 0.3 >= back) || !(redEnd + thin * 3 <= blueEnd)) {
  console.error(`  ⊘ 不可判：画布长宽比下红区/蓝区余量不足（0.3*armX=${(armX * 0.3).toFixed(1)}，redEnd+3*thin=${(redEnd + thin * 3).toFixed(1)}，blueEnd=${blueEnd.toFixed(1)}，back=${back.toFixed(1)}）⇒ 几何前提不成立，不是产品失败`);
  process.exit(3);
}
const dragXs = [x0 + thin / 16, x0 + thin / 8, x0 + thin * 3 / 16];
const midXs = [redEnd + thin * 2, redEnd + thin * 2.5, redEnd + thin * 3];

const run = async (tag, smudge) => {
  const layer = `L_${tag}`;
  await call("create_layer", { layer_id: layer, name: layer });
  await call("brush_stroke", {
    layer_id: layer, brush: "100%_Opaque", preview: false,
    points: [[x0, cy, 1], [redEnd, cy, 1]], size: redSize, color: [200, 40, 40],
  });
  const args = {
    layer_id: layer, brush: "100%_Opaque", preview: false,
    points: [[x0, cy, 1], [blueEnd, cy, 1]],
    size: thin, color: [40, 40, 200],
  };
  if (smudge !== null) args.brush_params = { smudge };
  const reply = await call("brush_stroke", args);
  if (reply?.ok !== true) return null;
  const sampled = await call("sample_colors", {
    points: [...dragXs.map((x) => [x, cy]), ...midXs.map((x) => [x, cy])],
  });
  const px = (sampled?.samples || []).map((z) => (z?.rgba || [0, 0, 0, 0]).slice(0, 3));
  if (px.length !== 6) return null;
  const avg = (arr) => ({
    r: arr.reduce((a, p) => a + p[0], 0) / arr.length,
    b: arr.reduce((a, p) => a + p[2], 0) / arr.length,
  });
  return { drag: avg(px.slice(0, 3)), mid: avg(px.slice(3, 6)), dragPx: px.slice(0, 3) };
};

const dflt = await run("dflt", null);
const zero = await run("zero", 0.0);
const one = await run("one", 1.0);
if (!dflt || !zero || !one) {
  console.error("  ⊘ 不可判：笔画或采样失败");
  process.exit(3);
}
console.log(`  ⊙ 缺省拖曳区 R=${dflt.drag.r.toFixed(1)}｜smudge 0.0 拖曳区 R=${zero.drag.r.toFixed(1)}｜smudge 1.0 拖曳区 R=${one.drag.r.toFixed(1)}｜smudge 1.0 中间 B=${one.mid.b.toFixed(1)} R=${one.mid.r.toFixed(1)}`);
console.log(`  ⊙ 拖曳区三点（smudge 1.0）：${one.dragPx.map((p) => `(${p[0]},${p[1]},${p[2]})`).join(" ")}`);

const span = Math.max(1, one.drag.r - zero.drag.r);
const defaultRise = dflt.drag.r - zero.drag.r;
if (defaultRise <= span / 3) {
  ok(`① 缺省只比 \`smudge: 0.0\` 高 ${defaultRise.toFixed(1)}，而 \`1.0\` 高 ${span.toFixed(1)} ⇒ **缺省远没到 1.0 的程度** ✓`);
} else {
  bad(`① 缺省比 \`smudge: 0.0\` 高 ${defaultRise.toFixed(1)}，而 \`1.0\` 只高 ${span.toFixed(1)} ⇒ 缺省本身就明显拖带`);
}

if (one.drag.r > zero.drag.r + 10) ok(`② \`smudge: 1.0\` 让拖曳区内 R **升高 ${(one.drag.r - zero.drag.r).toFixed(1)}** ⇒ **拖带了下面的红** ✓`);
else bad(`② \`smudge: 1.0\` 只让拖曳区 R 升高 ${(one.drag.r - zero.drag.r).toFixed(1)} ⇒ **拖带不明显**`);

const midCarry = one.mid.r - zero.mid.r;
const midDecay = one.drag.r > 0 ? one.mid.r / one.drag.r : 0;
if (midCarry > 50 && midDecay >= 0.7 && one.mid.r > one.mid.b) {
  ok(`③ 携带沿路径持续：中间 R=${one.mid.r.toFixed(1)} 比 0.0 基线 ${zero.mid.r.toFixed(1)} 高 ${midCarry.toFixed(1)}，为拖曳区 R=${one.drag.r.toFixed(1)} 的 ${(midDecay * 100).toFixed(0)}%（衰减 ${((1 - midDecay) * 100).toFixed(0)}% ≤ 30%），且 R > B=${one.mid.b.toFixed(1)} ⇒ 红主导沿路径搬运 ✓`);
} else {
  bad(`③ 携带未沿路径持续：中间 R=${one.mid.r.toFixed(1)}（0.0 基线 ${zero.mid.r.toFixed(1)}，差 ${midCarry.toFixed(1)}，须 > 50；拖曳区 R=${one.drag.r.toFixed(1)}，比值 ${midDecay.toFixed(2)}，须 ≥ 0.70；中间 B=${one.mid.b.toFixed(1)}，须 R > B）`);
}

if (fails.length > 0) { console.log(`\n  ✗ ${fails.length} 处不符（smudge 拖带）`); process.exit(1); }
console.log("\n  ✓ `smudge` 真的把下面的颜色带起来了");
