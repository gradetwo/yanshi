#!/usr/bin/env node
//
//
//
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-paint-mask-large-single-dab.mjs <base> <doc> <token>");
  process.exit(2);
}
const call = async (name, args) => {
  const url = `${base}/api/tools/${name}?doc=${encodeURIComponent(doc)}&token=${encodeURIComponent(token)}`;
  const response = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args ?? {}),
  });
  return response.json();
};
const layer = await call("create_layer", { layer_id: "layer_default", name: "l" });
if (layer.ok !== true && !String(layer.context?.detail ?? "").includes("已存在")) {
  console.error(`  ✗ create_layer ⇒ ${JSON.stringify(layer).slice(0, 120)}`);
  process.exit(1);
}
const summary = await call("get_document", {});
const docW = Number(summary.width ?? 64);
const docH = Number(summary.height ?? 64);
const size = Math.min(48, Math.floor(Math.min(docW, docH) * 0.7));
const cx = Math.round(docW / 2);
const cy = Math.round(docH / 2);
const maskId = `mask_dab_${Date.now().toString(36)}`;
const mask = await call("create_mask", {
  mask_id: maskId,
  shape: { kind: "rect", bbox: { x: 0, y: 0, w: docW, h: docH } },
});
if (mask.ok !== true) {
  console.error(`  ⊘ 不可判：建不出蒙版 ⇒ ${JSON.stringify(mask).slice(0, 160)}`);
  process.exit(3);
}
const painted = await call("paint_mask", {
  mask_id: maskId,
  points: [[cx, cy, 0.5]],
  size,
});
console.log(
  `  画布 ${docW}×${docH}｜单点 (${cx},${cy})｜size=${size}（dab 间距 ≈ ${(size / 4).toFixed(1)}）｜deposited=${painted.deposited}｜ok=${painted.ok}`,
);
if (painted.ok !== true) {
  console.error(`  ✗ paint_mask 本身失败：${JSON.stringify(painted).slice(0, 160)}`);
  process.exit(1);
}
if (painted.deposited !== true) {
  console.error(
    `  ✗ 单点 + 大笔刷**零沉积**（deposited=${painted.deposited}）⇒ 兜底位移小于 dab 间距（外部 D1：写死 4.0）`,
  );
  process.exit(1);
}
console.log("✓ paint_mask：单点 + 大笔刷真的沉积了（兜底位移随 size ⇒ 跨过 dab 间距）");
