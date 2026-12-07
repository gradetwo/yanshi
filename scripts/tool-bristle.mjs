#!/usr/bin/env node
//
//       `dabs_per_basic_radius`／`dabs_per_actual_radius`／`elliptical_dab_ratio`／`offset_by_speed*`
//
//
//
//
//
const base = (process.argv[2] || "").replace(/\/+$/, "");
if (!base) {
  console.error("用法: node scripts/tool-bristle.mjs <base-url>");
  process.exit(2);
}
const call = async (doc, token, tool, args) =>
  (
    await fetch(`${base}/api/tools/${tool}?doc=${doc}&token=${token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args || {}),
    })
  ).json();

async function measure(extra, tag) {
  const doc = `br_${tag}_${Date.now().toString(36)}`;
  const created = await (
    await fetch(`${base}/api/documents`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ doc_id: doc, width: 512, height: 512 }),
    })
  ).json();
  if (!created || !created.token) return null;
  const token = created.token;
  await call(doc, token, "create_layer", { layer_id: "L1", name: "L1" });
  // 恒定压感 + 直线（隔离掉压感锥度）
  const LINE = [];
  for (let i = 0; i <= 16; i += 1) LINE.push([40 + i * 26, 256, 1.0]);
  const args = {
    layer_id: "L1",
    object_id: "s",
    brush: "100%_Opaque",
    size: 64,
    opacity: 1.0,
    color: { r: 10, g: 10, b: 10, a: 255 },
    points: LINE,
  };
  Object.assign(args, extra || {});
  const replied = await call(doc, token, "brush_stroke", args);
  const raw = await call(doc, token, "render_region", {
    region: { x: 20, y: 180, w: 480, h: 152 },
    raw: true,
  });
  const url = raw && (raw.raw_url || raw.rawUrl);
  if (!url) return { replied, stats: null };
  const absolute = String(url).startsWith("http") ? String(url) : `${base}${url}`;
  const bytes = new Uint8Array(await (await fetch(absolute)).arrayBuffer());
  const W = Number(raw.width || 480);
  const H = Number(raw.height || 152);
  if (W * H * 4 !== bytes.length) return { replied, stats: null };
  const dark = (x, y) => {
    const at = (y * W + x) * 4;
    return bytes[at] + bytes[at + 1] + bytes[at + 2] < 600; // 白底上的墨 = 暗
  };
  const widths = [];
  const runs = [];
  const tops = [];
  for (let x = 0; x < W; x += 1) {
    let n = 0;
    let seg = 0;
    let inside = false;
    let first = -1;
    for (let y = 0; y < H; y += 1) {
      if (dark(x, y)) {
        n += 1;
        if (first < 0) first = y;
        if (!inside) {
          seg += 1;
          inside = true;
        }
      } else {
        inside = false;
      }
    }
    widths.push(n);
    runs.push(seg);
    tops.push(first);
  }
  const inked = widths.filter((v) => v > 0);
  const mean = (a) => a.reduce((p, c) => p + c, 0) / Math.max(1, a.length);
  const topsInked = tops.filter((v) => v >= 0);
  const topMean = mean(topsInked);
  return {
    replied,
    stats: {
      inkCols: inked.length,
      meanWidth: mean(inked),
      meanRuns: mean(runs.filter((_, i) => widths[i] > 0)),
      edgeStd: Math.sqrt(mean(topsInked.map((v) => (v - topMean) ** 2))),
    },
  };
}

const main = async () => {
  const bad = [];
  const plain = await measure(undefined, "plain");
  const rough = await measure(
    { brush_params: { dabs_per_basic_radius: 0.4, radius_by_random: 1.5 } },
    "rough",
  );
  const strands = await measure(
    { brush_params: { dabs_per_basic_radius: 0.4, offset_by_random: 1.5 } },
    "strands",
  );
  if (!plain || !plain.stats || !rough || !rough.stats || !strands || !strands.stats) {
    console.error(
      `❌ 判不了：量不到形状（plain=${JSON.stringify(plain && plain.replied).slice(0, 90)}｜rough=${JSON.stringify(rough && rough.replied).slice(0, 90)}）⇒ 退出码 3`,
    );
    process.exit(3);
  }
  const f = (v) => v.toFixed(2);
  console.log(`  (a) 默认：边缘标准差 ${f(plain.stats.edgeStd)}｜平均笔段 ${f(plain.stats.meanRuns)}｜平均宽 ${f(plain.stats.meanWidth)}`);
  console.log(`  (b) 半径随机：边缘标准差 ${f(rough.stats.edgeStd)}（${f(rough.stats.edgeStd / plain.stats.edgeStd)}×）`);
  console.log(`  (b) 位置随机：边缘标准差 ${f(strands.stats.edgeStd)}（${f(strands.stats.edgeStd / plain.stats.edgeStd)}×）｜平均笔段 ${f(strands.stats.meanRuns)}`);

  // (a) 默认要平滑
  if (plain.stats.edgeStd >= 4) {
    bad.push(`(a) 默认笔画的边缘太平滑（标准差 ${f(plain.stats.edgeStd)} 要求 < 4）⇒ 指标或默认值不对`);
  }
  // (b) 加旋钮要显著变毛
  const ratio = Math.max(rough.stats.edgeStd, strands.stats.edgeStd) / Math.max(1e-6, plain.stats.edgeStd);
  if (ratio < 2) {
    bad.push(`(b) 加上笔毛旋钮后边缘没有明显变毛（最大 ${f(ratio)}× 要求 ≥ 2×）⇒ 现有旋钮做不到，才需要动引擎`);
  }
  if (strands.stats.meanRuns <= 1.2) {
    bad.push(`(b) 没有任何组合让笔画**分股**（最大平均笔段 ${f(strands.stats.meanRuns)} 要求 > 1.2）`);
  }

  if (bad.length) {
    console.error(`❌ ${bad.length} 项没成立：${bad.join("｜")}`);
    process.exit(1);
  }
  console.log(
    `✓ 引擎本来就能做笔毛质感（无需改引擎）：光边 ${f(plain.stats.edgeStd)} ⇒ 毛边 ${f(ratio)}×，且位置随机能分股`,
  );
};

await main();
