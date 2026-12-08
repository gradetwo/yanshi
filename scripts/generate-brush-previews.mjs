#!/usr/bin/env node
import { mkdirSync, writeFileSync } from "node:fs";

const base = process.argv[2];
const outArg = process.argv.indexOf("--out");
const outDir = outArg > 0 ? process.argv[outArg + 1] : "assets/brush-previews";
if (!base) { console.error("用法: node scripts/generate-brush-previews.mjs <server-base> [--out DIR]"); process.exit(2); }
mkdirSync(outDir, { recursive: true });
const doc = "bp1";
const created = await fetch(`${base}/api/documents`, {
  method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ doc_id: doc, width: 900, height: 640 }),
}).then((r) => r.json());
const token = created.token;
if (!token) { console.error("建文档没拿到 token ⇒ 无法生成（不是成功）"); process.exit(1); }
const call = (tool, args) =>
  fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool, arguments: args }),
  }).then(async (r) => (r.ok ? r.json() : r.json().catch(() => ({ ok: false }))));

const list = await call("list_assets", { kind: "brush" });
const raw = list.assets || (list.data && list.data.assets) || [];
const brushes = raw
  .map((item) => (typeof item === "string" ? item : item.name || item.id || ""))
  .filter((name) => name.endsWith(".myb"));
if (!brushes.length) {
  console.error("没取到笔刷清单 ⇒ 无法生成；顶层键：" + JSON.stringify(Object.keys(list)));
  process.exit(1);
}
console.log(`  笔刷清单：${brushes.length} 支`);

const sanitize = (name) => name.replace(/[^A-Za-z0-9._-]/g, "_");

const fetchPng = async (blobHash) =>
  Buffer.from(await fetch(`${base}/api/blob/${blobHash}?doc=${doc}&token=${token}`).then((r) => r.arrayBuffer()));
const fallbacks = [
  { method: "size64", run: () => call("brush_preview", { brush: 0, size: 64 }) },
  { method: "pressure1", run: () => call("brush_preview", { brush: 0, size: 32,
      points: [[16, 16, 1], [40, 22, 1], [64, 16, 1]] }) },
  { method: "on_base", run: null },
];
const runTag = Date.now().toString(36);
const baseLayer = "Lprev_" + runTag;
await call("create_layer", { layer_id: baseLayer, name: "preview base" });
const paintBand = (suffix) => Promise.all([
  call("brush_stroke", { layer_id: baseLayer, object_id: "baseband_a_" + runTag + "_" + suffix, brush: "100%_Opaque", size: 48,
    color: { r: 60, g: 130, b: 200, a: 255 }, points: [[20, 40, 1], [80, 40, 1]] }),
  call("brush_stroke", { layer_id: baseLayer, object_id: "baseband_b_" + runTag + "_" + suffix, brush: "100%_Opaque", size: 48,
    color: { r: 226, g: 138, b: 52, a: 255 }, points: [[80, 40, 1], [150, 40, 1]] }),
]);
await paintBand("initial");
const rawPreview = async (brush, index) => {
  for (const step of fallbacks) {
    if (step.method === "on_base") {
      const oid = "smudge_" + brush.replace(/[^A-Za-z0-9._-]/g, "_") + "_" + runTag;
      await paintBand(String(index));
      const stroke = await call("brush_stroke", { layer_id: baseLayer, object_id: oid, brush, size: 28,
        points: [[26, 40, 1], [144, 40, 1]] });
      if (!stroke.ok) continue;
      const got = await call("get_object", { object_id: oid });
      const bbox = got && Array.isArray(got.bbox) ? got.bbox : null;
      if (bbox && bbox.length === 4) {
        const region = { x: bbox[0], y: bbox[1], w: bbox[2], h: bbox[3] };
        const rendered = await call("render_region", { region });
        if (rendered.ok && rendered.blob_hash) {
          return { png: await fetchPng(rendered.blob_hash), method: step.method };
        }
      }
      continue;
    }
    const preview = await step.run.call(null, brush);
    if (preview.ok && preview.blob_hash) return { png: await fetchPng(preview.blob_hash), method: step.method };
  }
  return null;
};
const index = { generated_from: "brush_preview", size: 24, files: {}, skipped: {} };
const used = new Set();
let made = 0, skipped = 0;
for (const brush of brushes) {
  const preview = await call("brush_preview", { brush, size: 24 });
  let png = null;
  let method = "direct";
  if (preview.ok && preview.blob_hash) {
    png = await fetchPng(preview.blob_hash);
  } else {
    const viaFallback = await rawPreview(brush, made + skipped);
    if (viaFallback) { png = viaFallback.png; method = viaFallback.method; }
  }
  if (!png) {
    index.skipped[brush] = (preview.context || {}).detail || "被拒绝";
    skipped += 1;
    continue;
  }
  if (!png.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) {
    index.skipped[brush] = "返回的不是 PNG（" + png.length + " 字节；mime 可能是 image/x-yanshi-raw）⇒ 拒绝写入";
    skipped += 1;
    continue;
  }
  let file = sanitize(brush) + ".png";
  let n = 2;
  while (used.has(file)) { file = sanitize(brush) + "_" + n + ".png"; n += 1; }
  used.add(file);
  writeFileSync(`${outDir}/${file}`, png);
  index.files[brush] = file;
  if (method !== "direct") { index.fallback = index.fallback || {}; index.fallback[brush] = method; }
  made += 1;
}
writeFileSync(`${outDir}/index.json`, JSON.stringify(index, null, 2) + "\n");
console.log(`  生成 ${made} 张预览 ✓（其中回退出图的 ${Object.keys(index.fallback || {}).length} 支 ✓）；仍无图 ${skipped} 支`);
if (skipped) {
  const reasons = Object.entries(index.skipped).slice(0, 4)
    .map(([k, v]) => k + " → " + String(v).slice(0, 40));
  console.log("  仍无图的前几支原因：" + reasons.join(" ｜ "));
}
if (Object.keys(index.fallback || {}).length) {
  const by = {};
  for (const v of Object.values(index.fallback)) by[v] = (by[v] || 0) + 1;
  console.log("  回退各级用量：" + JSON.stringify(by));
}
console.log(`  输出目录：${outDir}`);
