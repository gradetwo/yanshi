// 变异记录（恢复自 34b11963，日记注释剥离时被删）：
// **∴ 变异 ✓**：**∴ 去掉合成 ✗（**回退成按 255 直接比 ✓**）⇒ **∴ 四色全 254 ✗ ⇒ **∴ 全部必红 ✓**
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2] ?? "http://127.0.0.1:0";
const stamp = Date.now();

const post = async (path, body, doc, token) => {
  const query = doc ? `?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}` : "";
  const reply = await fetch(`${base}${path}${query}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body ?? {}),
  });
  return reply.json();
};

const CASES = [
  { name: "白", rgb: [255, 255, 255], expected: 0, strict: true },
  { name: "#fefefe", rgb: [254, 254, 254], expected: 1 },
  { name: "#e0e0e0", rgb: [224, 224, 224], expected: 31 },
  { name: "#343832", rgb: [52, 56, 50], expected: 205 },
];

let bad = 0;
const check = (ok, why) => {
  console.log(`  ${ok ? "✓" : "✗"} ${why}`);
  if (!ok) bad += 1;
};

for (const { name, rgb, expected, strict } of CASES) {
  const doc = `vd_${name.replace(/[^a-z0-9]/gi, "")}_${stamp}`;
  const created = await post("/api/documents", { doc_id: doc, width: 600, height: 400 });
  if (!created?.token) {
    console.log(`  ✗ ${name} ⇒ 建文档失败`);
    bad += 1;
    continue;
  }
  const token = created.token;
  await post("/api/tools/create_layer", { layer_id: "L", name: "L" }, doc, token);
  const r = await post(
    "/api/tools/brush_stroke",
    {
      layer_id: "L",
      brush: "calligraphy",
      color: { r: rgb[0], g: rgb[1], b: rgb[2], a: 255 },
      points: [[100, 200, 1], [300, 200, 1]],
      size: 54,
      preview: false,
    },
    doc,
    token,
  );
  const delta = r?.max_channel_delta;
  const ok = strict ? delta === expected : Math.abs(delta - expected) <= 1;
  check(
    ok,
    `${name} ⇒ max_channel_delta=${delta}（期望 ${strict ? "严格" : "±1 内"} ${expected}，fed_base=${r?.fed_base}）`,
  );
}

if (bad) {
  console.log(`  ✗ 可见幅度有 ${bad} 处不满足`);
  process.exit(1);
}
console.log("  ✓ max_channel_delta 量的是可见幅度（白/近白/灰/深 四色与独立 PNG 测量一致）");
