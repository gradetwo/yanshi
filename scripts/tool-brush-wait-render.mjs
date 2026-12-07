// **`brush_stroke` 的 `wait_for_render` 参数** ✓
//
//   ⇒ **∴ 实测 ✓**：`wait_for_render=true ⇒ preview_calls=1` ✓／`false ⇒ **0**` ✗／不给 ⇒ `1` ✓
//
//   ① `wait_for_render: true` ⇒ `preview_calls === 1`（**∴ 等了预览 ✓**）
//   ② `wait_for_render: false` ⇒ `preview_calls === 0`（**∴ 跳过了预览 ✓**）
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2] ?? "http://127.0.0.1:0";
const doc = `waitr_${Date.now()}`;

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

const created = await call("create_layer", { layer_id: "wr_L", name: "wr_L" });
if (created.body?.ok !== true) {
  console.log(`  ✗ 建层失败：${JSON.stringify(created.body).slice(0, 160)}`);
  process.exit(1);
}

let bad = 0;
const check = (ok, why) => {
  console.log(`  ${ok ? "✓" : "✗"} ${why}`);
  if (!ok) bad += 1;
};

const stroke = async (wait, index) => {
  const args = {
    layer_id: "wr_L",
    brush: "pointy_ink",
    color: { r: 30, g: 60, b: 120, a: 255 },
    points: [],
    size: 20,
    preview: false,
  };
  const y = 40 + index * 60;
  args.points = [[40, y, 1], [140, y + 40, 1], [260, y, 1]];
  if (wait !== undefined) args.wait_for_render = wait;
  const r = await call("brush_stroke", args);
  return r.body?.timings ?? {};
};

const waited = await stroke(true, 0);
const skipped = await stroke(false, 1);
const defaulted = await stroke(undefined, 2);

console.log(`  wait=true  ⇒ preview_calls=${waited.preview_calls}｜raster_calls=${waited.raster_calls}`);
console.log(`  wait=false ⇒ preview_calls=${skipped.preview_calls}｜raster_calls=${skipped.raster_calls}`);
console.log(`  不给参数   ⇒ preview_calls=${defaulted.preview_calls}｜raster_calls=${defaulted.raster_calls}`);

check(waited.preview_calls === 1, `wait=true ⇒ preview_calls 精确为 1（实测 ${waited.preview_calls}）`);
check(skipped.preview_calls === 0, `wait=false ⇒ preview_calls 精确为 0（实测 ${skipped.preview_calls}）`);
check(defaulted.preview_calls === 1, `不给参数 ⇒ preview_calls 为 1（缺省 = true，实测 ${defaulted.preview_calls}）`);
check(
  [waited, skipped, defaulted].every((t) => typeof t.raster_calls === "number" && t.raster_calls > 0),
  `三笔都真的落过笔（raster_calls 都 > 0：${waited.raster_calls}/${skipped.raster_calls}/${defaulted.raster_calls}）`,
);

if (bad) {
  console.log(`  ✗ wait_for_render 有 ${bad} 处不满足`);
  process.exit(1);
}
console.log("  ✓ wait_for_render：false 时 preview_calls 精确为 0，true 与缺省时精确为 1（语义，不看时间）");
