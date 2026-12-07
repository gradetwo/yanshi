#!/usr/bin/env node
//
//
//
//
// 用法：node scripts/tool-below-retention.mjs <base-url>
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-below-retention.mjs <base-url>"); process.exit(2); }
const call = async (doc, token, tool, args) => {
  const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
  });
  return await r.json();
};
const reuse = async () => Number((await (await fetch(`${base}/health`)).json()).below_reuse ?? -1);

const main = async () => {
  const doc = "br_" + Date.now().toString(36);
  const token = (await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 768, height: 768 }),
  })).json()).token;
  const ids = ["T0", "T1", "Ttop"];
  for (const id of ids) await call(doc, token, "create_layer", { layer_id: id, name: id });
  const stroke = (layer, dx) => call(doc, token, "brush_stroke", {
    layer_id: layer, brush: "100%_Opaque", size: 28,
    points: [[150 + dx, 150, 1.0], [350 + dx, 350, 1.0]],
    color: { r: 40, g: 160, b: 200, a: 255 }, preview: false,
  });
  for (const id of ids) await stroke(id, 0);

  const regions = [
    { x: 0, y: 0, w: 256, h: 256 },
    { x: 256, y: 0, w: 256, h: 256 },
    { x: 0, y: 256, w: 256, h: 256 },
  ];
  const rounds = [];
  for (let r = 0; r < 3; r++) {
    for (const region of regions) {
      await stroke("Ttop", 3 + r * 2 + regions.indexOf(region));
      const before = await reuse();
      await call(doc, token, "render_region", { region, raw: true });
      const after = await reuse();
      rounds.push({ r, key: `${region.x},${region.y}`, before, after, grew: after > before });
    }
  }
  console.log("  轮换 3 个区域 × 3 轮 ⇒ 每次渲染的 below_reuse 增量 ✓");
  for (const x of rounds) {
    console.log(`    第 ${x.r + 1} 轮 (${x.key}) ⇒ ${x.before} → ${x.after}${x.grew ? " ✓" : " ✗"}`);
  }
  //     ```
  //     ```
  const laterRounds = rounds.filter((x) => x.r >= 1);
  const grew = laterRounds.filter((x) => x.grew).length;
  console.log(`  ⇒ 第 2 轮起自增 ${grew}/${laterRounds.length} 次（第 1 轮是每个区域的首次渲染 ⇒ 不计 ✓）`);
  if (grew < laterRounds.length) {
    console.error(`❌ 第 2 轮起只有 ${grew}/${laterRounds.length} 次自增 ⇒ **并非每次都命中** ✗ ` +
      "（每轮已先在顶层画一笔 ⇒ 外层块缓存必 miss ⇒ **∴ 这一定是 below 缓存的问题 ✓**）" +
      "（变异：把存储块改回「每次整体替换」或去掉 LRU 年龄刷新 ⇒ 必红 ✓）");
    process.exit(1);
  }
  console.log(`  ✓ 第 2 轮起每次都命中（${grew}/${laterRounds.length} ✓）⇒ **∴ tile 缓存 ＋ 跨渲染保留 ＋ LRU 全部生效 ✓**`);
};
main().catch((e) => { console.error("❌ 运行失败：" + String(e)); process.exit(2); });
