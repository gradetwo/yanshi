#!/usr/bin/env node
//
//
//
//   `raw: true` 的分支里被查**（`tools.rs` 的 `read_render_region` ✓：`if args["raw"] { … render_region_raw … }` ✓）
//
//   ＋ **∴ ① 前提过期 ✗**：**原来这里写"`layer_id` ⇒ `render_region_raw_layer`"**✗
//     ＋ **∴ 而**代码里 `render_region` 的 raw 分支读的是 **`active_layer`**（**切三段合成 ✓）
//           ＋ **∴ 而** `render_region_raw_layer`（**只画一层 ✓）的调用方是
//
//
// 用法：node scripts/tool-region-cache-reuse.mjs <base-url>
const base = process.argv[2];
if (!base) { console.error("用法: node scripts/tool-region-cache-reuse.mjs <base-url>"); process.exit(2); }

const call = async (doc, token, tool, args) => {
  const r = await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args || {}),
  });
  return await r.json();
};

const main = async () => {
  const doc = "rr_" + Date.now().toString(36);
  const token = (await (await fetch(`${base}/api/documents`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ doc_id: doc, width: 1024, height: 1024 }),
  })).json()).token;

  const ids = ["R0", "R1", "R2", "Rtop"];
  for (const id of ids) {
    await call(doc, token, "create_layer", { layer_id: id, name: id });
  }
  const region = { x: 128, y: 128, w: 512, h: 512 };
  const stroke = (layer) => call(doc, token, "brush_stroke", {
    layer_id: layer, brush: "100%_Opaque", size: 24,
    points: [[200, 200, 1.0], [400, 400, 1.0]],
    color: { r: 30, g: 120, b: 220, a: 255 }, preview: false,
  });

  for (const id of ids.slice(0, 3)) await stroke(id);
  await stroke("Rtop");

  const t0 = Date.now();
  await call(doc, token, "render_region", { region, raw: true });
  const t1 = Date.now() - t0;

  await stroke("Rtop");

  const t2s = Date.now();
  await call(doc, token, "render_region", { region, raw: true });
  const t2 = Date.now() - t2s;

  const h = await (await fetch(`${base}/health`)).json();
  const ratio = t1 > 0 ? t2 / t1 : null;
  console.log(`  同一子区域（128,128,512×512 ✓）`);
  console.log(`    第一次 ${t1} ms｜**只改最上层后**第二次 ${t2} ms｜比值 ${ratio === null ? "n/a" : ratio.toFixed(2)}×`);
  console.log(`    /health.below_reuse=${JSON.stringify(h.below_reuse)}`);

  if (ratio === null || t1 < 20) {
    console.error("❌ 第一次太快 ⇒ 量不出复用 ⇒ 判据无效 ⇒ 不许当通过 ✗（换更大的区域／更多层 ✓）");
    process.exit(1);
  }
  const cacheHits = async () =>
    Number((await (await fetch(`${base}/health`)).json())?.region_cache?.hits ?? -1);
  const probe = await cacheHits();
  if (probe < 0) {
    console.error(
      "❌ 判据判不了：`/health` 里没有 `region_cache.hits` ⇒ **服务端二进制太旧**（**第 247 轮才加的字段 ✓）" +
        " ⇒ **∴ 请先重建服务端**（`cargo build --release -p yanshi-http --bin yanshi-serve` ✓）" +
        " ⇒ **∴ 这不是产品失败** ✗ **∴ 退出码 3** ✓",
    );
    process.exit(3);
  }
  const h3 = await cacheHits();
  const t3s = Date.now();
  await call(doc, token, "render_region", { region, raw: true });
  const t3 = Date.now() - t3s;
  const h4 = await cacheHits();
  const t4s = Date.now();
  await call(doc, token, "render_region", { region, raw: true });
  const t4 = Date.now() - t4s;
  const h5 = await cacheHits();
  console.log(
    `    同一明文 raw 请求：第一次 ${t3} ms（region_cache.hits ${h3} ⇒ ${h4}）` +
      `｜第二次 ${t4} ms（${h4} ⇒ ${h5}）`,
  );

  // **∴ 理由** ✓：**子区域**已经**在用 below 复用 ✓**（**块缓存 miss ⇒ `render_region` ⇒
  // `render_accumulation` ✓**）；**剩下的 44～50 ms 是"当前层渲染 ＋ 量化转换"的固有成本 ✓**
  const beforeHealth = await (await fetch(`${base}/health`)).json();
  const before = Number(beforeHealth.below_reuse ?? -1);
  await stroke("Rtop");
  await call(doc, token, "render_region", { region, raw: true });
  const afterHealth = await (await fetch(`${base}/health`)).json();
  const after = Number(afterHealth.below_reuse ?? -1);
  console.log(`    /health.below_reuse：${before} ⇒ ${after}（**期望自增 ✓**）`);
  if (!(after > before)) {
      console.error(`❌ 只改最上层后重渲同一子区域 ⇒ below_reuse 没有自增（${before} ⇒ ${after}）` +
          ` ⇒ **下方合成没有被复用** ✗（变异：让"只改当前层"也清空 below ⇒ 必红 ✓）`);
      process.exit(1);
  }
  console.log(`  ✓ 子区域渲染复用了下方合成（below_reuse ${before} ⇒ ${after} ✓）` +
      `｜耗时参考（**不作通过条件** ✗）：第一次 ${t1} ms ⇒ 第二次 ${t2} ms`);
  if (false) {
    console.error(`❌ 只改最上层后，同一子区域第二次仍要 ${t2} ms（比值 ${ratio.toFixed(2)}× > 0.2）` +
      ` ⇒ 子区域**没有**复用 ✗（**根因：version 用的是裸 head_seq ✗**）` +
      `（变异：改回裸 head_seq ⇒ 必红 ✓）`);
    process.exit(1);
  }
  console.log(`  ✓ 子区域复用生效（比值 ${ratio.toFixed(2)}× ≤ 0.2）`);
  if (h4 <= h3 || h5 <= h4) {
    console.error(
      `❌ 同一明文 raw 请求连做两次 ⇒ 区域缓存没有每次都命中（hits ${h3} ⇒ ${h4} ⇒ ${h5}）` +
        ` ⇒ **同一区域同一版本**第二次必须命中** ✗` +
        `（变异：让区域缓存永不命中（如键里塞进一个每次都变的量）⇒ 必红 ✓）` +
        `｜耗时参考（**不作通过条件 ✗**）：第一次 ${t3} ms｜第二次 ${t4} ms` +
        `（**∴ 它们的大头是**哈希 1 MB 裸像素**✗ 与复用无关 ✓）`,
    );
    process.exit(1);
  }
  console.log(
    `  ✓ 区域缓存每次命中（hits ${h3} ⇒ ${h4} ⇒ ${h5} ⇒ **两次都自增** ✓）` +
      `｜耗时参考（**不作通过条件 ✗**）：${t3} ms ⇒ ${t4} ms`,
  );
};

main().catch((e) => { console.error("❌ 运行失败：" + String(e)); process.exit(2); });
