#!/usr/bin/env node
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-render-memory-attribution.mjs <base-url> [--side 2048]");
  process.exit(2);
}
const sideArg = process.argv.indexOf("--side");
const SIDE = sideArg > 0 ? Number(process.argv[sideArg + 1]) : 2048;

const rss = async () => {
  for (let i = 0; i < 40; i += 1) {
    const first = await (await fetch(`${base}/health`)).json();
    await new Promise((r) => setTimeout(r, 120));
    const second = await (await fetch(`${base}/health`)).json();
    if (first.rss_bytes === second.rss_bytes && first.rss_bytes) return Number(first.rss_bytes);
  }
  return null;
};
const call = async (doc, token, tool, args) =>
  (
    await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })
  ).json();

const mb = (bytes) => (bytes === null ? "?" : (bytes / 1048576).toFixed(0));

const main = async () => {
  const rows = [];
  for (const layers of [1, 2, 3, 4]) {
    const doc = `attr_${layers}_${Date.now().toString(36)}`;
    const created = await (
      await fetch(`${base}/api/documents`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ doc_id: doc, width: SIDE, height: SIDE }),
      })
    ).json();
    if (!created || !created.token) {
      console.error("❌ 判不了：建不了文档 ⇒ 退出码 3");
      process.exit(3);
    }
    const token = created.token;
    for (let i = 0; i < layers; i += 1) {
      await call(doc, token, "create_layer", { layer_id: `L${i}`, name: `L${i}` });
    }
    const before = await rss();
    const painted = await call(doc, token, "render_region", {
      region: { x: 0, y: 0, w: SIDE, h: SIDE },
      raw: true,
    });
    if (!painted || painted.ok !== true) {
      console.error(`❌ 判不了：${layers} 层渲染失败（${JSON.stringify(painted).slice(0, 140)}）⇒ 退出码 3`);
      process.exit(3);
    }
    const after = await rss();
    rows.push({ layers, before, after, delta: after !== null && before !== null ? after - before : null });
    console.log(
      `  ${layers} 层：渲染前 ${mb(before)} MB ⇒ 渲染后 ${mb(after)} MB｜增量 ${mb(rows[rows.length - 1].delta)} MB｜每层均摊 ${rows[rows.length - 1].delta === null ? "?" : (rows[rows.length - 1].delta / 1048576 / layers).toFixed(0)} MB`,
    );
  }
  const one = rows.find((r) => r.layers === 1)?.delta ?? null;
  const four = rows.find((r) => r.layers === 4)?.delta ?? null;
  if (one === null || four === null) {
    console.error("❌ 判不了：没量到 1 层或 4 层的增量 ⇒ 退出码 3");
    process.exit(3);
  }
  const ratio = four / Math.max(1, one);
  console.log(
    `  ⇒ 4 层 / 1 层 = ${ratio.toFixed(2)}×（线性应为 ~4×；明显更大 => 有"同时持有"或分配器驻留的放大）`,
  );
  console.log(
    ratio > 5.0
      ? "  ⇒ 结论：**超线性**（>5×）=> 修法要盯「同时在用／持有到很晚」的那一批缓冲，而不是单层大小"
      : "  ⇒ 结论：接近**线性**（≤5×）=> 修法可以从「把每层的单块变小／复用」入手",
  );
};

await main();
