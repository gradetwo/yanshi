//
//
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2] ?? "http://127.0.0.1:0";
const doc = `mcd_${Date.now()}`;
const docCreated = await fetch(`${base}/api/documents`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 400, height: 400 }),
});
if (!docCreated.ok) {
  console.log(`  ✗ 建文档失败：HTTP ${docCreated.status}`);
  process.exit(1);
}
const token = (await docCreated.json())?.token ?? "";
if (!token) {
  console.log("  ✗ 建文档没拿到 token");
  process.exit(1);
}

const call = async (name, args) => {
  const reply = await fetch(
    `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args) },
  );
  return { ok: reply.ok, body: await reply.json() };
};

const created = await call("create_layer", { layer_id: "mcd_L", name: "mcd_L" });
if (created.body?.ok !== true) {
  console.log(`  ✗ 建层失败：${JSON.stringify(created.body).slice(0, 160)}`);
  process.exit(1);
}

let bad = 0;
const check = (ok, why) => {
  console.log(`  ${ok ? "✓" : "✗"} ${why}`);
  if (!ok) bad += 1;
};

const stroke = async (brush) => {
  const points = [];
  for (let i = 0; i < 10; i += 1) points.push([20 + (100 * i) / 9, 20 + (100 * i) / 9, 1]);
  const r = await call("brush_stroke", {
    layer_id: "mcd_L",
    brush,
    color: { r: 30, g: 60, b: 120, a: 255 },
    points,
    size: 20,
    opacity: 0.5,
    preview: false,
    wait_for_render: true,
  });
  return r.body ?? {};
};

const thin = await stroke("thin_watercolor");
const ink = await stroke("pointy_ink");

console.log(
  `  薄涂 thin_watercolor ⇒ painted=${thin.painted_pixels}｜max_channel_delta=${thin.max_channel_delta}`,
);
console.log(
  `  实心 pointy_ink      ⇒ painted=${ink.painted_pixels}｜max_channel_delta=${ink.max_channel_delta}`,
);

check(
  typeof thin.max_channel_delta === "number" && thin.painted_pixels > 0 && thin.max_channel_delta <= 16,
  `薄涂笔：画了（painted>0）但幅度很小（max_channel_delta ≤ 16，实测 ${thin.max_channel_delta}）`,
);
check(
  typeof ink.max_channel_delta === "number" && ink.max_channel_delta >= 100,
  `实心笔：可见幅度很大（max_channel_delta ≥ 100，实测 ${ink.max_channel_delta}）`,
);
check(
  typeof thin.max_channel_delta === "number" &&
    typeof ink.max_channel_delta === "number" &&
    ink.max_channel_delta > thin.max_channel_delta,
  `两者有区分力（${ink.max_channel_delta} > ${thin.max_channel_delta}）`,
);

//
const outside = [
  [300, 300],
  [360, 40],
  [40, 360],
  [360, 360],
];
const outSamples = await call("sample_colors", { points: outside });
const dirty = [];
for (let i = 0; i < outside.length; i += 1) {
  const rgba = (outSamples.body?.samples ?? [])[i]?.rgba;
  if (!Array.isArray(rgba)) continue;
  if (rgba[0] !== 255 || rgba[1] !== 255 || rgba[2] !== 255) dirty.push({ at: outside[i], rgba });
}

check(
  dirty.length === 0,
  `薄涂笔画**之外**全白（幽灵矩形防护；实测脏点 ${dirty.length} 个${dirty.length ? "：" + JSON.stringify(dirty) : ""}）`,
);

if (bad) {
  console.log(`  ✗ max_channel_delta 有 ${bad} 处不满足`);
  process.exit(1);
}
console.log("  ✓ max_channel_delta 能区分「画了」与「看得见」");
