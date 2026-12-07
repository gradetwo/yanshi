#!/usr/bin/env node
//
//
//
// 用法：node scripts/tool-brush-speed.mjs <server-base> <doc-id> <token>
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-brush-speed.mjs <base> <doc> <token>");
  process.exit(3);
}
const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args),
  });
  return { status: reply.status, body: await reply.json() };
};
const BRUSH = "Clouds";
const XS = [60, 140, 220, 300, 340];
const points = (stepMs) =>
  XS.map((x, i) => [x, 100, 1, i * stepMs]);
const draw = async (layer, stepMs) => {
  await call("create_layer", { layer_id: layer, name: layer });
  const written = await call("brush_stroke", {
    layer_id: layer,
    brush: BRUSH,
    color: { r: 20, g: 20, b: 20 },
    brush_params: { dabs_per_second: 200.0 },
    points: points(stepMs),
    preview: false,
  });
  if (written.status !== 200 || written.body?.ok !== true) {
    console.log(`  ✗ brush_stroke 失败（HTTP ${written.status}）：${JSON.stringify(written.body).slice(0, 200)}`);
    process.exit(1);
  }
  const measured = await call("analyze_region", { region: { x: 0, y: 0, w: 400, h: 200 } });
  await call("delete_layer", { layer_id: layer });
  const brightness = measured.body?.avg_brightness;
  if (typeof brightness !== "number") {
    console.log(`  ✗ analyze_region 没给 avg_brightness（${JSON.stringify(measured.body).slice(0, 160)}）`);
    process.exit(3);
  }
  return brightness;
};
const fast = await draw("speed_fast", 5);      // 每段 5ms
const slow = await draw("speed_slow", 500);    // 每段 500ms（慢 100 倍）
console.log(`  快笔（每段 5ms）  ⇒ avg_brightness = ${fast.toFixed(4)}`);
console.log(`  慢笔（每段 500ms）⇒ avg_brightness = ${slow.toFixed(4)}`);
const darker = fast - slow;
if (darker < 0.05) {
  console.log(`  ✗ 慢笔没有明显更暗（差 ${darker.toFixed(4)} < 0.05）⇒ 时间基间距没起作用`);
  process.exit(1);
}
console.log(`  ✓ 慢笔明显更暗（差 ${darker.toFixed(4)}）⇒ 笔速真的影响墨量`);
