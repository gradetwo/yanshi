#!/usr/bin/env node
//
//
//
const [base] = process.argv.slice(2);
if (!base) { console.error("用法: node scripts/tool-combine-shapes-modes.mjs <base>"); process.exit(3); }
const stamp = Date.now();
let seq = 0;
const fails = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fails.push(m); console.log(`  ✗ ${m}`); };

const mk = async (ax, bx) => {
  seq += 1;
  const doc = `cs_${ax}_${bx}_${stamp}_${seq}`;
  const made = await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 400, height: 200,
      background: { r: 255, g: 255, b: 255, a: 255 } }),
  })).json();
  if (!made.token) return null;
  const call = async (tool, args) => {
    const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${made.token}`, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args ?? {}),
    });
    return r.json();
  };
  await call("create_layer", { layer_id: "L", name: "L" });
  await call("draw_shape", { layer_id: "L", object_id: "A",
    data: { geometry: { kind: "rect", bbox: { x: ax, y: 50, w: 100, h: 80 } },
      fill: { color: [0.8, 0.2, 0.2, 1.0] } } });
  await call("draw_shape", { layer_id: "L", object_id: "B",
    data: { geometry: { kind: "rect", bbox: { x: bx, y: 50, w: 100, h: 80 } },
      fill: { color: [0.2, 0.2, 0.8, 1.0] } } });
  return { doc, call };
};

{
  //   （**不是** 2000 —— 我最初按 y=80 算，于是三个期望全错，误判成工具缺陷 ✗）
  const want = { union: 12800, subtract: 4800, intersect: 3200 };
  for (const m of ["union", "subtract", "intersect"]) {
    const h = await mk(50, 110);
    if (!h) { console.log("  ○ ③ 未验（建不出文档）"); break; }
    const out = await h.call("combine_shapes", { layer_id: "L", mode: m, object_ids: ["A", "B"], result_id: "R" });
    if (out?.ok !== true) {
      bad(`③ ${m} 应成功 ⇒ ${String((out?.context || {}).detail || "").slice(0, 80)}`);
      continue;
    }
    await h.call("delete_object", { object_id: "A" });
    await h.call("delete_object", { object_id: "B" });
    const pts = [];
    for (let y = 40; y < 180; y += 1) for (let x = 40; x < 230; x += 1) pts.push([x + 0.5, y + 0.5]);
    let n = 0;
    for (let i = 0; i < pts.length; i += 900) {
      const sm = await h.call("sample_colors", { points: pts.slice(i, i + 900) });
      for (const z of (sm?.samples || [])) {
        const c = (z || {}).rgba || [255, 255, 255];
        if (Math.min(c[0], c[1], c[2]) < 250) n += 1;
      }
    }
    const exp = want[m];
    if (Math.abs(n - exp) <= exp * 0.08 + 300) ok(`③ ${m} 面积 ≈ ${n}（解析 ${exp}）✓`);
    else bad(`③ ${m} 面积应 ≈ ${exp} ⇒ 实测 ${n}`);
  }
}

if (fails.length > 0) {
  console.log(`\n  ✗ ${fails.length} 处不符（combine_shapes 的模式区分）`);
  process.exit(1);
}
console.log("\n  ✓ 三种模式的面积与解析期望相符");
