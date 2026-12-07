#!/usr/bin/env node
//
//
//
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-blob-gc-integrity.mjs <base> <doc> <token>");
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

// **先做一批"会产生 blob"的正常操作**：笔触（位图）、选区、复制图层、再删掉
await call("create_layer", { layer_id: "L", name: "L" });
await call("brush_stroke", {
  layer_id: "L", brush: "100%_Opaque", points: [[10, 10, 1], [50, 50, 1]],
  size: 8, color: [40, 40, 40], preview: true,
});
await call("create_selection", {
  selection_id: "S", mode: "new",
  shape: { kind: "polygon", points: [[5, 5], [40, 5], [40, 40], [5, 40]] },
});
await call("duplicate_layer", { layer_id: "L", new_layer_id: "L2" });
await call("delete_layer", { layer_id: "L2" });

const report = await call("blob_gc", { ttl_days: 0, dry_run: true });
if (report?.ok !== true) {
  console.error(`  ⊘ 不可判：blob_gc 失败（${JSON.stringify((report?.context || {}).detail || "").slice(0, 120)}）`);
  process.exit(3);
}
//   `active: {blobs,bytes}`、`collectible: {blobs,bytes}`、`hashes: {active:[…], collectible:[…]}`）
const hashes = report.hashes || {};
const active = new Set(hashes.active || []);
const collectible = new Set(hashes.collectible || []);

// ① 它真的看过这份文档
if ((report.documents_considered ?? 0) >= 1) ok(`① documents_considered=${report.documents_considered} ✓`);
else bad(`① documents_considered=${report.documents_considered} ⇒ 它没看任何文档 ⇒ 后面两条无意义`);

// ② 同一批 blob 不能既活跃又可回收
const both = [...collectible].filter((h) => active.has(h));
if (both.length === 0) ok(`② 活跃与可回收**互斥** ✓（active ${active.size} 个、collectible ${collectible.size} 个）`);
else bad(`② 有 ${both.length} 个 blob **同时**在 active 与 collectible 里 ⇒ ${both.slice(0, 3).join(",")}`);

console.log(`  ⊙ 实测：GC 前 active ${active.size} 个、collectible ${collectible.size} 个`);
const run = await call("blob_gc", { ttl_days: 0, dry_run: false, confirm: true });
if (run?.ok !== true) {
  console.error(`  ⊘ 不可判：真跑 blob_gc 失败（${JSON.stringify((run?.context || {}).detail || "").slice(0, 100)}）`);
  process.exit(3);
}
const after = await call("blob_gc", { ttl_days: 0, dry_run: true });
const afterCollectible = new Set((after?.hashes || {}).collectible || []);
const afterActive = new Set((after?.hashes || {}).active || []);
if (afterCollectible.size === 0) ok(`③ 真跑一次 GC 后 **孤儿 = 0** ✓（回收了 ${collectible.size} 个）`);
else bad(`③ 真跑一次 GC 后仍有 ${afterCollectible.size} 个孤儿 ⇒ ${[...afterCollectible].slice(0, 3).join(",")}`);
// **活跃的必须还在**（GC 不许误删）
const lost = [...active].filter((h) => !afterActive.has(h));
if (lost.length === 0) ok(`④ 活跃 blob **一个没少** ✓（${active.size} ⇒ ${afterActive.size}）`);
else bad(`④ GC **误删了 ${lost.length} 个活跃 blob** ⇒ ${lost.slice(0, 3).join(",")}`);

if (fails.length > 0) { console.log(`\n  ✗ ${fails.length} 处不符（blob 完整性）`); process.exit(1); }
console.log("\n  ✓ blob_gc 的完整性：互斥且无孤儿");
