#!/usr/bin/env node
//
//
//      （`clipped_out: true` 或报错 —— 不是挂死、不是静默 ok）
//
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-erase-shape-canvas-clip.mjs <base> <doc> <token>");
  process.exit(3); // ⊘ 不可判：用法/前提不成立（不是产品失败）
}

const call = async (name, args, timeoutMs = 20_000) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  try {
    const reply = await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args),
      signal: AbortSignal.timeout(timeoutMs),
    });
    return await reply.json();
  } catch (e) {
    return { ok: false, timedOut: true, context: { detail: `请求失败或超时：${e.message}` } };
  }
};

//   而 if_exists: "reuse" 让它幂等（重复跑不报错）
const layerReply = await call("create_layer", { layer_id: "L1", name: "A", if_exists: "reuse" });
if (layerReply && layerReply.ok === false && !/已存在/.test(String(layerReply.context?.detail ?? ""))) {
  console.log(`  ⊘ 不可判：建层失败 ${JSON.stringify(layerReply.context?.detail ?? "")}`);
  process.exit(3);
}

const fails = [];
const check = (ok, msg) => { if (!ok) fails.push(msg); console.log(`  ${ok ? "✓" : "✗"} ${msg}`); };

const mk = (x, y, w, h) => ({
  layer_id: "L1",
  shape: { kind: "rect", x, y, w, h },
  size: 40,
});

const inside = await call("smart_erase_shape", mk(20, 20, 100, 80));
check(inside.ok === true, `① 画布内的 shape 必须成功 ⇒ ok=${inside.ok}｜${JSON.stringify(inside.context?.detail ?? "").slice(0, 80)}`);

const t0 = Date.now();
const outside = await call("smart_erase_shape", mk(1e7, 1e7, 100, 80));
const ms = Date.now() - t0;
check(!outside.timedOut, `②a 画布外 shape 必须在 20s 内返回（挂死也算红）⇒ 实际 ${ms} ms`);
const why = outside.clipped_out === true || outside.ok === false || /无交集|画布/.test(String(outside.context?.detail ?? ""));
check(why, `②b 必须**明确说**（clipped_out 或报错或提「画布」）⇒ ${JSON.stringify({ ok: outside.ok, clipped_out: outside.clipped_out, detail: String(outside.context?.detail ?? "").slice(0, 80) })}`);

if (fails.length) {
  console.log(`\n  ✗ ${fails.length} 处不符（擦除区域的画布裁剪）`);
  process.exit(1);
}
console.log("\n  ✓ 擦除区域裁到画布，且不误拒画布内的用法");
