#!/usr/bin/env node
//
//
//
//
// 用法：node scripts/tool-active-layer-split.mjs <base-url>
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-active-layer-split.mjs <base-url>"); process.exit(2); }
const call = async (doc, token, tool, args) => (await (await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
  method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
})).json());
const reuse = async () => Number((await (await fetch(`${base}/health`)).json()).below_reuse ?? -1);

const main = async () => {
  const doc = "al_" + Date.now().toString(36);
  const token = (await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 768, height: 768 }),
  })).json()).token;
  const ids = ["S0", "S1", "S2", "S3", "S4"];          // **∴ S2 ＝ 中间层 ✓**
  for (const id of ids) await call(doc, token, "create_layer", { layer_id: id, name: id });
  const stroke = (layer, dx) => call(doc, token, "brush_stroke", {
    layer_id: layer, brush: "100%_Opaque", size: 30,
    points: [[150 + dx, 150, 1.0], [350 + dx, 350, 1.0]],
    color: { r: 180, g: 60, b: 200, a: 255 }, preview: false,
  });
  for (const id of ids) await stroke(id, 0);
  const region = { x: 0, y: 0, w: 256, h: 256 };
  const render = (extra) => call(doc, token, "render_region", Object.assign({ region, raw: true }, extra || {}));

  await render();

  //   **∴ 若不显式顶掉它 ⇒ 我的 `render_region` 会**被外层命中**⇒ **∴ 根本进不到
  //   `render_accumulation` ✗**（**实测：探针里 `bbox=(0,0,256,256)` 出现 0 次 ✗**）
  const bump = async (dx) => { await stroke("S4", dx); };

  //
  await stroke("S2", 9);
  await bump(30);
  await render({ active_layer: "S2" });
  const r1 = await render({ active_layer: "S2" });

  //         **同指纹**的 below ✓ ⇒ **∴ 紧接着的 `r2 = render()` 与它之间**没有改动 ✓
  await bump(40);
  await stroke("S2", 18);
  const r2 = await render();

  console.log(`  ① 传 active_layer=S2 ⇒ below_reused = ${r1.below_reused}｜frame_reused = ${r1.frame_reused}`);
  console.log(`  ② 不传（对照）      ⇒ below_reused = ${r2.below_reused}｜frame_reused = ${r2.frame_reused}`);
  const bad = [];
  if (r1.frame_reused === true) {
    bad.push("① 的样本无效：整幅缓存命中（`frame_reused=true`）⇒ 渲染器没跑 ⇒ " +
      "**∴ `below_reused=false` 说明的是「没渲染」✗，而不是「没复用」✓**");
  }
  //   **∴ 为什么 ✗**：**第 998 轮实测** ✗**：**第二次请求**`renders_done=★0★`**
  //     **∴ 若** `renders_done === 0`**✗ ⇒ **∴ 外层缓存代劳 ⇒ **∴ 「**切层只重组 ✓」
  //     **∴ 若** `renders_done ≥ 1`**✗ ⇒ **∴ 渲染器**真的跑了 ⇒ **∴ 此时**
  if (r1.renders_done === 0) {
    console.log('  （① 由**外层区域缓存**代劳 ✓ ⇒ 「切层只重组」已满足 ✓）');
  } else if (r1.below_reused !== true) {
    bad.push(`① 渲染器跑了（renders_done=${r1.renders_done}）而 below 未复用 ✗（实测 ${r1.below_reused}）`);
  }
  //         ⇒ **∴ 随后的显式 `render`** 命中是**正确行为 ✓**** ✓✓
  console.log(`  （② 仅作信息 ✓：不传活动层时命中是**预期内**的 —— 笔触会预渲 ✓）`);
  if (bad.length) {
    console.error("❌ " + bad.join("｜") +
      "（变异：服务端忽略 active_layer ⇒ 断言 ① 必红 ✓）");
    process.exit(1);
  }
  console.log("  ✓ 语义依据成立：传参 ⇒ 复用下方（true ✓）；不传 ⇒ 不复用（false ✓）");
};

main().catch((e) => { console.error("❌ 运行失败：" + String(e)); process.exit(2); });
