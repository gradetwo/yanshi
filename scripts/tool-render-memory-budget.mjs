#!/usr/bin/env node
//
//
//
//
// 用法：node scripts/tool-render-memory-budget.mjs <base-url> [预算 MB]
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-render-memory-budget.mjs <base-url> [预算 MB]");
  process.exit(2);
}
const BUDGET_MB = Number(process.argv[3] || "800");
const SAMPLES = ["sample-oil", "sample-watercolor", "sample-lake", "sample-yanshi"];

const call = async (doc, token, tool, args) =>
  (
    await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })
  ).json();

const rssMb = async () => {
  const health = await (await fetch(`${base}/health`)).json();
  return typeof health.rss_bytes === "number" ? health.rss_bytes / 1048576 : null;
};

const main = async () => {
  const doc = `memb_${Date.now().toString(36)}`;
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 4096, height: 4096 }),
    })
  ).json();
  if (!created || !created.token) {
    console.error("❌ 判不了：建不了 4K 文档 ⇒ 退出码 3");
    process.exit(3);
  }
  const token = created.token;
  const { readFileSync } = await import("node:fs");
  let i = 0;
  for (const name of SAMPLES) {
    i += 1;
    let png;
    try {
      png = readFileSync(`web/samples/${name}.png`);
    } catch (error) {
      console.error(`❌ 判不了：夹具 web/samples/${name}.png 读不到（${error.message}）⇒ 退出码 3`);
      process.exit(3);
    }
    const layer = `R${i}`;
    await call(doc, token, "create_layer", { layer_id: layer, name: layer });
    const up = await (
      await fetch(`${base}/api/blob?doc=${doc}&token=${token}`, {
        method: "POST",
        headers: { "content-type": "image/png" },
        body: png,
      })
    ).json();
    if (!up || !up.blob_hash) {
      console.error(`❌ 判不了：上传 ${name} 失败（${JSON.stringify(up).slice(0, 140)}）⇒ 退出码 3`);
      process.exit(3);
    }
    const w = up.decoded_from ? up.decoded_from.width : 900;
    const h = up.decoded_from ? up.decoded_from.height : 640;
    const imported = await call(doc, token, "import_image", {
      layer_id: layer,
      bitmap: { blob_hash: up.blob_hash, size: up.size, mime_type: up.mime_type },
      region: { x: ((i - 1) % 2) * 2000, y: Math.floor((i - 1) / 2) * 2000, w, h },
    });
    if (!imported || imported.ok !== true) {
      console.error(`❌ 判不了：import_image 失败（${JSON.stringify(imported).slice(0, 140)}）⇒ 退出码 3`);
      process.exit(3);
    }
  }
  const before = await rssMb();
  if (before === null) {
    console.error("❌ 判不了：/health 没有 rss_bytes ⇒ 这条判据量不到账 ⇒ 退出码 3");
    process.exit(3);
  }
  await call(doc, token, "render_region", { region: { x: 0, y: 0, w: 4096, h: 4096 } });
  const after = await rssMb();
  const delta = after - before;
  console.log(
    `  4K ＋ ${SAMPLES.length} 层真实素材：渲染前 ${before.toFixed(0)} MB ⇒ 渲染后 ${after.toFixed(0)} MB` +
      `｜增量 ${delta.toFixed(0)} MB（预算 ${BUDGET_MB} MB）｜像素本身只有 ${(4096 * 4096 * 4 / 1048576).toFixed(0)} MB/层`,
  );
  if (delta > BUDGET_MB) {
    console.error(
      `❌ 整幅 4K 渲染这一步吃掉了 ${delta.toFixed(0)} MB（预算 ${BUDGET_MB} MB）` +
        `⇒ 工作缓冲太大（f32 全幅 = 268 MB/个）⇒ 8K 必 OOM（DEF-03）`,
    );
    process.exit(1);
  }
  console.log(`✓ 整幅 4K 渲染的内存增量 ${delta.toFixed(0)} MB ≤ 预算 ${BUDGET_MB} MB`);
};

await main();
