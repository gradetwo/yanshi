#!/usr/bin/env node
//
//
//   ④ 同一次调用里**不许**既 `deterministic` 又缩放后仍返回 `ok=true`
//
const [base] = process.argv.slice(2);
if (!base) {
  console.error("用法: node scripts/check-export-deterministic-refuses-scale.mjs <base>");
  process.exit(3);
}
const stamp = Date.now();
const doc = `det_${stamp}`;
let TOK = "";
const made = await (await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 512, height: 512 }),
})).json();
TOK = made.token;
if (!TOK) { console.error("  ⊘ 不可判：建不出文档"); process.exit(3); }
const post = async (tool, args) => {
  const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${TOK}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args ?? {}),
  });
  return r.json();
};
await post("create_layer", { layer_id: "L", name: "L" });

const fails = [];
const ok = (m) => console.log(`  ✓ ${m}`);
const bad = (m) => { fails.push(m); console.log(`  ✗ ${m}`); };

const a = await post("export_png", { path: `d1_${stamp}.png`, deterministic: true, max_edge: 256 });
const aDetail = String((a.context || {}).detail || "");
if (a?.ok === false && /缩放/.test(aDetail)) ok(`① deterministic ＋ max_edge 被拒，且说清是缩放问题`);
else bad(`① deterministic ＋ max_edge **必须**被拒并提到「缩放」⇒ 实测 ok=${a?.ok}｜detail=${aDetail.slice(0, 70)}`);

const b = await post("export_png", { path: `d2_${stamp}.png`, deterministic: true });
if (b?.ok === true && b.width === 512) ok(`② deterministic 全幅被接受（${b.width}×${b.height}）`);
else bad(`② deterministic 全幅**必须**被接受 ⇒ 实测 ok=${b?.ok}｜width=${b?.width}`);

const c = await post("export_png", { path: `d3_${stamp}.png`, deterministic: false, max_edge: 256 });
if (c?.ok === true && c.width === 256 && c.scaled === true) ok(`③ 非 deterministic ＋ max_edge 生效（${c.width}×${c.height}，scaled=true）`);
else bad(`③ 非 deterministic ＋ max_edge **必须**生效 ⇒ 实测 ok=${c?.ok}｜width=${c?.width}｜scaled=${c?.scaled}`);

// ④ 二次确认：det ＋ width/height 也必须拒（不是只拦 max_edge）
const d = await post("export_png", { path: `d4_${stamp}.png`, deterministic: true, width: 256, height: 256 });
if (d?.ok === false) ok("④ deterministic ＋ width/height 也被拒（两种写法一致）");
else bad(`④ deterministic ＋ width/height **必须**被拒 ⇒ 实测 ok=${d?.ok}`);

if (fails.length > 0) {
  console.log(`\n  ✗ ${fails.length} 处不符（deterministic 必须拒绝缩放）`);
  process.exit(1);
}
console.log("\n  ✓ deterministic 的三条边界都成立（拒绝缩放／接受全幅／关掉后可缩放）");
