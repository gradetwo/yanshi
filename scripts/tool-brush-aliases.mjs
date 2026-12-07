#!/usr/bin/env node
//
//
// 用法：node scripts/tool-brush-aliases.mjs <server-base> <doc-id> <token>
import { readFileSync } from "node:fs";

const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-brush-aliases.mjs <base> <doc> <token>");
  process.exit(3);
}
const swatch = async (params) => {
  const url = `${base}/api/tools/swatch_brush_strokes?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const reply = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      brushes: ["Classic_Paint"],
      brush_params: params,
      read_canvas: true,
      size: 24,
      paths: [[[130, 120, 0.8], [190, 120, 0.8]]],
    }),
  });
  return { status: reply.status, body: await reply.json() };
};
const GROUPS = [
  ["hand_jitter", { slow_tracking: 0.8, tracking_noise: 0.8, offset_by_random: 0.8 }],
  ["speed_gain", { speed1_gamma: 1.6, speed2_gamma: 1.6, speed1_slowness: 1.6, speed2_slowness: 1.6 }],
  ["color_variance", { change_color_h: 0.5, change_color_v: 0.5, change_color_hsl_s: 0.5 }],
  ["smudge_amount", { smudge: 0.7, smudge_length: 0.7, smudge_transparency: 0.7 }],
];
const strip = (value) => {
  const copy = JSON.parse(JSON.stringify(value));
  for (const key of ["timings", "duration_ms", "elapsed_ms"]) delete copy[key];
  return JSON.stringify(copy, Object.keys(copy).sort());
};
let bad = 0;
{
  const source = readFileSync(new URL("../crates/yanshi-server/src/tools.rs", import.meta.url), "utf8");
  for (const [alias, real] of GROUPS) {
    const pattern = new RegExp(`"${alias}"\\s*=>\\s*Some\\(&\\[([^\\]]*)\\]\\)`);
    const hit = source.match(pattern);
    if (!hit) {
      console.log(`  ✗ ${alias}：源码里找不到别名声明`);
      bad += 1;
      continue;
    }
    const declared = hit[1].split(",").map((entry) => entry.trim().replace(/^"|"$/g, "")).filter(Boolean).sort();
    const expected = Object.keys(real).sort();
    const same = JSON.stringify(declared) === JSON.stringify(expected);
    console.log(`  ${same ? "✓" : "✗"} ${alias} 的展开项：源码 ${JSON.stringify(declared)}｜期望 ${JSON.stringify(expected)}`);
    if (!same) bad += 1;
  }
}
//   这块底只属于本判据的夹具；swatch 本身仍不写文档（`tool-swatch.mjs` ③ 守）。
{
  const call = async (tool, args) => {
    const r = await fetch(`${base}/api/tools/${tool}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args),
    });
    return r.json();
  };
  await call("create_layer", { layer_id: "alias_base", name: "alias_base" });
  await call("fill", { layer_id: "alias_base", data: { color: { r: 20, g: 20, b: 20, a: 255 }, region: { x: 0, y: 0, w: 160, h: 240 } } });
  await call("fill", { layer_id: "alias_base", data: { color: { r: 230, g: 230, b: 230, a: 255 }, region: { x: 160, y: 0, w: 160, h: 240 } } });
}
for (const [alias, real] of GROUPS) {
  const viaAlias = await swatch({ [alias]: 0.8 });
  const value = Object.values(real)[0];
  const viaReal = await swatch(Object.fromEntries(Object.keys(real).map((key) => [key, value])));
  if (viaAlias.status !== 200 || viaReal.status !== 200) {
    console.log(`  ✗ ${alias}: swatch 失败（${viaAlias.status} / ${viaReal.status}）`);
    bad += 1;
    continue;
  }
  const same = strip(viaAlias.body) === strip(viaReal.body);
  console.log(`  ${same ? "✓" : "✗"} ${alias} ≡ ${Object.keys(real).join(" + ")}（笔触逐字节${same ? "相同" : "不同"}）`);
  if (!same) bad += 1;
}
if (bad) {
  console.log(`  ✗ 语义别名有 ${bad} 组与真名组不等价`);
  process.exit(1);
}
console.log("  ✓ 四组语义别名都与各自展开的真名组逐字节等价");
