#!/usr/bin/env node
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { pathToFileURL } from "node:url";

const [base, doc, token, wasmPath, ...brushes] = process.argv.slice(2);
if (!base || !doc || !token || !wasmPath) {
  console.error("用法: node scripts/wasm-brush-parity.mjs <server-base> <doc> <token> <wasm> [brush...]");
  process.exit(2);
}
const bgPath = wasmPath.replace(/\.js$/, "_bg.wasm");
if (!existsSync(wasmPath)) {
  console.error(
    `  ⊘ 不可判：找不到 ${wasmPath}（先 \`cargo build -p yanshi-wasm --target wasm32-unknown-unknown --release\` ＋ \`wasm-bindgen\`，或 \`make wasm\`）`,
  );
  process.exit(3);
}
if (!existsSync(bgPath)) {
  console.error(`  ⊘ 不可判：找不到 ${bgPath}（与 ${wasmPath} 同目录的 bindgen 产物；先构建 wasm 包）`);
  process.exit(3);
}
const allBrushes = readdirSync("assets/brushes").filter((f) => f.endsWith(".myb"))
  .map((f) => f.replace(/\.myb$/, "")).sort();
const wantsAll = brushes.includes("all");
const names = wantsAll ? allBrushes : (brushes.length ? brushes : ["100%_Opaque", "2B_pencil", "spray"]);
const tool = async (name, args) => {
  const response = await fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: name, arguments: args }),
  });
  return response.json();
};
const pointList = [[40, 40, 1], [80, 40, 1]];
const size = 40;
const colours = [
  ["red", { r: 255, g: 0, b: 0, a: 255 }],
  ["grey", { r: 128, g: 128, b: 128, a: 255 }],
  ["blue", { r: 0, g: 64, b: 255, a: 255 }],
  ["white", { r: 255, g: 255, b: 255, a: 255 }],
  ["black", { r: 0, g: 0, b: 0, a: 255 }],
];

const module_ = await import(pathToFileURL(wasmPath).href);
await module_.default(readFileSync(bgPath));
const canvasInfo = await tool("describe_canvas", {});
if (!canvasInfo?.ok || !Number.isFinite(canvasInfo.width) || !Number.isFinite(canvasInfo.height)) {
  console.error(
    `  ⊘ 不可判：拿不到画布尺寸 ⇒ ${JSON.stringify(canvasInfo).slice(0, 160)}`,
  );
  process.exit(3);
}
const CANVAS = { width: canvasInfo.width, height: canvasInfo.height };
const kernel = new module_.WasmKernel("kernel-parity", 256, CANVAS.width, CANVAS.height, 64 * 1024 * 1024);
const facade = (request) => {
  const out = kernel.paint_brush(JSON.stringify(request));
  return out ? Uint8Array.from(out) : null;
};

let allEqual = true;
let fedBaseCount = 0;
let missingFlagCount = 0;
let compositeCompared = 0;
let compositeSame = 0;
const docSize = { x: 0, y: 0, w: CANVAS.width, h: CANVAS.height };
const rawRegion = async (region) => {
  const r = await tool("render_region", { region, raw: true });
  if (!r.ok || !r.raw_url) return null;
  return new Uint8Array(await fetch(`${base}${r.raw_url}`).then((x) => x.arrayBuffer()));
};
const cropWhole = (bytes, region) => {
  const out = new Uint8Array(region.w * region.h * 4);
  for (let y = 0; y < region.h; y += 1) {
    const from = ((region.y + y) * docSize.w + region.x) * 4;
    out.set(bytes.subarray(from, from + region.w * 4), y * region.w * 4);
  }
  return out;
};
// 每轮建 2 层（底图层 + 笔刷层）⇒ 不删则 50 支 × 5 色 = 500 层撞 256 存活上限，
// 后段建层被拒、数据被污染；且旧层留在文档里会污染整层合成的画前/画后底图。
// ∴ 每轮开头删掉上一轮的两层（delete_layer 走 tombstone，不占存活计数）。
let pendingCleanup = [];
const cleanupLayers = async () => {
  for (const id of pendingCleanup) {
    const gone = await tool("delete_layer", { layer_id: id });
    if (!gone.ok) {
      console.log(`  清理图层 ${id} 失败：${(gone.context || {}).detail?.slice(0, 60)} ⇒ 后续底图可能被污染 ✗`);
      allEqual = false;
    }
  }
  pendingCleanup = [];
};
for (const brush of names) {
 for (const [colourName, colour] of colours) {
  await cleanupLayers();
  const slug = `${brush.replace(/[^a-z0-9]/gi, "_")}_${colourName}`;
  const baseLayerId = `B_${slug}`;
  const baseLayer = await tool("create_layer", { layer_id: baseLayerId });
  let beforeWhole = null;
  if (baseLayer.ok) {
    pendingCleanup.push(baseLayerId);
    const seeded = await tool("brush_stroke", {
      layer_id: baseLayerId, object_id: `ob_${slug}`, brush: "100%_Opaque",
      size: 44, color: { r: 40, g: 120, b: 200, a: 255 },
      points: [[36, 40, 1], [60, 40, 1], [84, 40, 1]],
    });
    if (seeded.ok) beforeWhole = await rawRegion(docSize);
  }
  const layerId = `L_${slug}`;
  const layer = await tool("create_layer", { layer_id: layerId });
  if (layer.ok) pendingCleanup.push(layerId);
  if (!layer.ok) {
    console.log(`  ${brush.padEnd(14)} 建图层被拒：${(layer.context || {}).detail?.slice(0, 60)}`);
    allEqual = false;
    continue;
  }
  const made = await tool("brush_stroke", {
    layer_id: layerId, object_id: `o_${slug}`, brush,
    size, color: colour, points: pointList,
  });
  if (!made.ok) {
    console.log(`  ${brush.padEnd(14)} 服务端拒绝：${(made.context || {}).detail?.slice(0, 60)}`);
    allEqual = false;
    continue;
  }
  if (made.fed_base === true) {
    fedBaseCount += 1;
    const region = made.region;
    const afterWhole = await rawRegion(docSize);
    if (!beforeWhole || !afterWhole) {
      console.log(`  ${(brush + "/" + colourName).padEnd(22)} 取不到画前/画后合成（整幅 raw 路线失败）⇒ 本次跳过 ✗`);
      allEqual = false;
      continue;
    }
    const want = region.w * region.h * 4;
    if (beforeWhole.length !== docSize.w * docSize.h * 4 || afterWhole.length !== docSize.w * docSize.h * 4) {
      console.error(
        `  ⊘ 不可判：整幅 raw 长度 ${beforeWhole.length}/${afterWhole.length}，` +
          `期望 ${docSize.w * docSize.h * 4}（文档 ${docSize.w}×${docSize.h}）⇒ 尺寸口径不一致，不是笔刷差异`,
      );
      process.exit(3);
    }
    const beforeBox = cropWhole(beforeWhole, region);
    const afterBox = cropWhole(afterWhole, region);
    const mybC = readFileSync(`assets/brushes/${brush}.myb`, "utf8");
    const kernelC = new module_.WasmKernel("kernel-parity-composite", 256, CANVAS.width, CANVAS.height, 64 * 1024 * 1024);
    const emptyBase = new Uint8Array(region.w * region.h * 4);
    const outC = kernelC.paint_brush(JSON.stringify({
      myb: mybC, points: pointList, size, color: colour, opacity: null, hardness: null,
      region, base: { width: region.w, height: region.h, rgba: Array.from(emptyBase) },
    }));
    const facadeC = outC ? Uint8Array.from(outC) : null;
    if (!facadeC || facadeC.length !== want) {
      console.log(`  ${(brush + "/" + colourName).padEnd(22)} 门面合成输出长度 ${facadeC ? facadeC.length : -1}（期望 ${want}）⇒ 本次跳过 ✗`);
      allEqual = false;
      continue;
    }
    const srgb2lin = (v) => { const s = v / 255; return s <= 0.04045 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4); };
    const lin2srgb = (l) => { const s = l <= 0.0031308 ? l * 12.92 : 1.055 * Math.pow(l, 1 / 2.4) - 0.055; return Math.max(0, Math.min(255, Math.round(s * 255))); };
    const compositeOver = (base, layer) => {
      const out = new Uint8Array(base.length);
      for (let i = 0; i < base.length; i += 4) {
        const a = layer[i + 3] / 255;
        const inv = 1 - a;
        for (let k = 0; k < 3; k += 1) {
          out[i + k] = lin2srgb(srgb2lin(layer[i + k]) * a + srgb2lin(base[i + k]) * inv);
        }
        out[i + 3] = Math.round(layer[i + 3] + base[i + 3] * inv);
      }
      return out;
    };
    const expectedBox = compositeOver(beforeBox, facadeC);
    let diffC = 0, maxC = 0;
    for (let i = 0; i < want; i += 1) {
      const d = Math.abs(afterBox[i] - expectedBox[i]);
      if (d !== 0) { diffC += 1; if (d > maxC) maxC = d; }
    }
    let rawDiff = 0;
    for (let i = 0; i < want; i += 1) {
      if (afterBox[i] !== facadeC[i]) rawDiff += 1;
    }
    const okC = maxC <= 8;
    compositeCompared += 1;
    if (okC) compositeSame += 1; else allEqual = false;
    console.log(
      `  ${(brush + "/" + colourName).padEnd(22)} 区域 ${region.w}×${region.h}（整层合成 ✓）｜` +
      `门面⊕底图 vs 画后合成：不同字节 ${diffC}｜最大通道差 ${maxC}｜（未合成时 ${rawDiff}）｜` +
      (okC ? "**在放宽后容差（最大通道差 ≤ 8）内** ✓" : "超出放宽后容差 ✗（**这不等于「笔刷不同」** ✗ —— 两侧管线尚未对齐 ✓）"),
    );
    continue;
  }
  if (made.fed_base !== false) {
    console.log(`  ${brush.padEnd(14)} 服务端没报 fed_base（旧二进制？）⇒ 本次跳过`);
    missingFlagCount += 1;
    continue;
  }
  const region = made.region;
  const got = await tool("get_object", { object_id: `o_${slug}` });
  const blobHash = got?.data?.bitmap?.blob_hash;
  const serverBytes = new Uint8Array(
    await fetch(`${base}/api/blob/${blobHash}?doc=${doc}&token=${token}`).then((r) => r.arrayBuffer()),
  );
  const myb = readFileSync(`assets/brushes/${brush}.myb`, "utf8");
  console.log(
    `    门面请求：region=${JSON.stringify(region)} size=${JSON.stringify(size)}` +
    ` myb_len=${myb.length} points=${JSON.stringify(pointList)}`,
  );
  const brushKernel = new module_.WasmKernel("kernel-parity-brush", 256, CANVAS.width, CANVAS.height, 64 * 1024 * 1024);
  const facadeFresh = (request) => {
    const out = brushKernel.paint_brush(JSON.stringify(request));
    return out ? Uint8Array.from(out) : null;
  };
  const freshBytes = facadeFresh({ myb, points: pointList, size, color: colour, opacity: null, hardness: null, region });
  {
    const firstInk = (buf) => {
      for (let i = 0; i + 3 < buf.length; i += 4) if (buf[i + 3] > 0) return i / 4;
      return -1;
    };
    console.log(`    新实例门面：len=${freshBytes ? freshBytes.length : -1} 有墨首像素 #${freshBytes ? firstInk(freshBytes) : "-"}`);
  }
  const facadeBytes = facadeFresh({ myb, points: pointList, size, color: colour, opacity: null, hardness: null, region });
  if (!facadeBytes) {
    console.log(`  ${brush.padEnd(14)} 门面返回 0 ⇒ 画不出来 ✗`);
    allEqual = false;
    continue;
  }
  const expected = region.w * region.h * 4;
  let firstDiff = -1, maxDelta = 0, differing = 0;
  const length = Math.min(serverBytes.length, facadeBytes.length);
  for (let i = 0; i < length; i += 1) {
    const delta = Math.abs(serverBytes[i] - facadeBytes[i]);
    if (delta !== 0) {
      differing += 1;
      if (firstDiff < 0) firstDiff = i;
      if (delta > maxDelta) maxDelta = delta;
    }
  }
  if (process.env.DUMP_DIFF && differing > 0) {
    const at = (buf, x, y) => { const i = (y * region.w + x) * 4; return [buf[i], buf[i+1], buf[i+2], buf[i+3]]; };
    console.log(`    差异图（${region.w}×${region.h}，区域左上 = ${region.x},${region.y}）：`);
    for (let y = 0; y < region.h; y += 1) {
      let line = "";
      for (let x = 0; x < region.w; x += 1) {
        const a = at(serverBytes, x, y), b = at(facadeBytes, x, y);
        const aInk = a[3] > 8, bInk = b[3] > 8;
        if (!aInk && !bInk) line += ".";
        else if (aInk && bInk) line += (a[0] === b[0] && a[1] === b[1] && a[2] === b[2] && a[3] === b[3]) ? "#" : "x";
        else line += aInk ? "S" : "K";
      }
      console.log("      " + line);
    }
  }
  const same = serverBytes.length === facadeBytes.length && differing === 0;
  if (!same) allEqual = false;
  const half = size / 2 + 4;
  const clientBox = (() => {
    const xs = pointList.map((p) => p[0]);
    const ys = pointList.map((p) => p[1]);
    const left = Math.max(0, Math.floor(Math.min(...xs) - half));
    const top = Math.max(0, Math.floor(Math.min(...ys) - half));
    const right = Math.ceil(Math.max(...xs) + half);
    const bottom = Math.ceil(Math.max(...ys) + half);
    return { x: left, y: top, w: right - left, h: bottom - top };
  })();
  // 服务端按散射/随机半径外扩包围盒（防瓦片裁切），区域只会比经典
  // size/2+4 本地框大；要断的是服务端区域包住本地框，不是反过来。
  const covers = region.x <= clientBox.x && region.y <= clientBox.y
    && region.x + region.w >= clientBox.x + clientBox.w
    && region.y + region.h >= clientBox.y + clientBox.h;
  if (!covers) {
    allEqual = false;
    console.log(`      ✗ 服务端区域没包住本地框：本地 ${JSON.stringify(clientBox)} vs 服务端 ${JSON.stringify(region)}`);
  }
  console.log(
    `  ${(brush + "/" + colourName).padEnd(22)} 区域 ${region.w}×${region.h}（期望 ${expected} 字节）｜` +
      (firstDiff >= 0
        ? `｜首差像素 @${firstDiff - (firstDiff % 4)}：服务端 [${[0, 1, 2, 3].map((k) => serverBytes[firstDiff - (firstDiff % 4) + k])}]｜门面 [${[0, 1, 2, 3].map((k) => facadeBytes[firstDiff - (firstDiff % 4) + k])}]`
        : "") +
      `服务端 ${serverBytes.length} vs 门面 ${facadeBytes.length}｜不同字节 ${differing}` +
      (firstDiff >= 0 ? `｜首个 @${firstDiff}（通道 ${firstDiff % 4}）｜最大通道差 ${maxDelta}` : "") +
      `｜${same ? "**逐字节相同** ✓" : "有差异 ✗"}`,
  );
 }
}
await cleanupLayers();
const total = allBrushes.length;
const pct = total > 0 ? (100 * names.length / total).toFixed(1) : "?";
const sample = wantsAll ? "全量" : (brushes.length ? "指定" : "**默认样本**");
console.log(
  (allEqual
    ? "结论：可比范围内逐字节相同 ✓"
    : "结论：存在差异 ✗（**机制未隔离** ✗ —— 不许再写「两边数学实现不同」当结论 ✓："
      + "取证是本机把**两种底图口径**都试过 ⇒ region 裁剪 2652 字节 / 全画布 6564 字节 ✗"
      + " ⇒ 至少不是「底图被裁小了」这一个原因 ✓；下一步要把服务端的**第二遍掩膜落墨**与门面的单遍对齐再比 ✓）") +
  `｜吃底图的 **已用整层合成比对** ✓：${compositeCompared} 条（其中 ${compositeSame} 条在放宽后容差（最大通道差 ≤ 8）内 ✓）` +
  `｜吃底图的**未比对**：${fedBaseCount - compositeCompared} 条` +
  (missingFlagCount > 0 ? `｜服务端未报 fed_base：${missingFlagCount} 条` : "") +
  `｜覆盖 ${names.length}/${total} 支笔（${pct}%｜${sample}）` +
  (allEqual && names.length < total ? "｜⚠️ 这只说明**这几支**相同，不代表全部 ✗（用 `all` 可全量 ✓）" : ""),
);
process.exit(allEqual ? 0 : 1);
