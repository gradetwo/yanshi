//
//
//
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2] ?? "http://127.0.0.1:0";
const doc = `md_${Date.now()}`;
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
const call = async (name, args) => {
  const reply = await fetch(
    `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`,
    { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args) },
  );
  return reply.json();
};
await call("create_layer", { layer_id: "L", name: "L" });
const r = await call("medium_stroke", {
  layer_id: "L",
  medium: "watercolor",
  points: [[60, 200, 1], [320, 220, 1]],
  size: 30,
  color: { r: 200, g: 60, b: 40, a: 255 },
  load: 1.0,
});
console.log(`  medium_stroke ⇒ paint_delta=${r?.paint_delta}｜painted_pixels=${r?.painted_pixels}｜ok=${r?.ok}`);

let bad = 0;
const check = (ok, why) => {
  console.log(`  ${ok ? "✓" : "✗"} ${why}`);
  if (!ok) bad += 1;
};
const delta = r?.paint_delta;
check(
  typeof delta === "number" && Number.isInteger(delta) && delta >= 0 && delta <= 255,
  `paint_delta 是 0..255 的整数（实测 ${delta}）`,
);
check(
  !(typeof r?.painted_pixels === "number" && r.painted_pixels > 0) || (typeof delta === "number" && delta > 0),
  `改了像素 ⇒ 幅度必须 > 0（painted_pixels=${r?.painted_pixels}｜paint_delta=${delta}）`,
);

if (bad) {
  console.log(`  ✗ paint_delta 有 ${bad} 处不满足`);
  process.exit(1);
}
console.log("  ✓ medium_stroke 报真正的落墨幅度（paint_delta），与 brush_stroke 的 max_channel_delta 同义不同名");
