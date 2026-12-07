#!/usr/bin/env node
//
//
// 用法：node scripts/kernel-brush-parity.mjs <server-base> <doc> <token> <pkg/yanshi_wasm.js 路径> [笔刷名...]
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
/// **多种颜色** ✓（第 70 轮：此前只试过红色 ✗ ⇒ 颜色数学若真有分歧，这一步就会抓出来 ✓）：
/// 纯红 / 半灰 / 饱和蓝 / 白 / 黑 —— 覆盖色相 ✓、低饱和 ✓、极值 ✓。
const colours = [
  ["red", { r: 255, g: 0, b: 0, a: 255 }],
  ["grey", { r: 128, g: 128, b: 128, a: 255 }],
  ["blue", { r: 0, g: 64, b: 255, a: 255 }],
  ["white", { r: 255, g: 255, b: 255, a: 255 }],
  ["black", { r: 0, g: 0, b: 0, a: 255 }],
];

const module_ = await import(pathToFileURL(wasmPath).href);
await module_.default(readFileSync(bgPath));
// **★ 画布尺寸必须问服务端 ✗ 不许写死 ★**（2641 轮实测 ✓；外部「测量工具要先被测量」✓）
const canvasInfo = await tool("describe_canvas", {});
if (!canvasInfo?.ok || !Number.isFinite(canvasInfo.width) || !Number.isFinite(canvasInfo.height)) {
  console.error(
    `  ⊘ 不可判：拿不到画布尺寸 ⇒ ${JSON.stringify(canvasInfo).slice(0, 160)}`,
  );
  process.exit(3);
}
const CANVAS = { width: canvasInfo.width, height: canvasInfo.height };
const kernel = new module_.WasmKernel("kernel-parity", 256, CANVAS.width, CANVAS.height, 64 * 1024 * 1024);
/// 收 JSON 请求 ⇒ 成功给像素 ✓、失败给 null ✓（内核返回 `Option<Vec<u8>>` ✓ ⇒ 可区分 ✓）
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
/// 取整幅原始 RGBA（`raw:true` ✓ ⇒ CAS 里的裸像素 ✓）。
const rawRegion = async (region) => {
  const r = await tool("render_region", { region, raw: true });
  if (!r.ok || !r.raw_url) return null;
  return new Uint8Array(await fetch(`${base}${r.raw_url}`).then((x) => x.arrayBuffer()));
};
/// 从整幅里裁出 `region`（行主序 RGBA ✓）。
const cropWhole = (bytes, region) => {
  const out = new Uint8Array(region.w * region.h * 4);
  for (let y = 0; y < region.h; y += 1) {
    const from = ((region.y + y) * docSize.w + region.x) * 4;
    out.set(bytes.subarray(from, from + region.w * 4), y * region.w * 4);
  }
  return out;
};
for (const brush of names) {
 for (const [colourName, colour] of colours) {
  const slug = `${brush.replace(/[^a-z0-9]/gi, "_")}_${colourName}`;
  const baseLayerId = `B_${slug}`;
  const baseLayer = await tool("create_layer", { layer_id: baseLayerId });
  let beforeWhole = null;
  if (baseLayer.ok) {
    const seeded = await tool("brush_stroke", {
      layer_id: baseLayerId, object_id: `ob_${slug}`, brush: "100%_Opaque",
      size: 44, color: { r: 40, g: 120, b: 200, a: 255 },
      points: [[36, 40, 1], [60, 40, 1], [84, 40, 1]],
    });
    if (seeded.ok) beforeWhole = await rawRegion(docSize);
  }
  const layerId = `L_${slug}`;
  const layer = await tool("create_layer", { layer_id: layerId });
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
  //（`render_region` 回的是 PNG ✗，对象 blob 只是**那一笔**✗，不是整层 ✓）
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
    //   门面必须喂同一份透明底图（全零），而不是画前整幅合成。
    //   若 CI 显示门面拒空底图（输出空），再改走备选：把测试笔直接画在底色层上、
    //   每对后删层（`delete_layer`），使层内容即合成内容——本轮先不做。
    //   **第二轮注（2026-10-30，盒上实测钉死，断言未动）**：C⑧ 仍红不是门面底图没换——
    //   换底图已生效（未合成差 2197→8160），红在服务端一侧：空层底图取回的是**带文档白底**的
    //   渲染（`render_region_raw_layer` 叠了背景），服务端在白底上落笔 ⇒ 笔触对象带不透明白晕
    //   （实测：空层红笔 fringe [255,244,242,255]，与白底上门面输出逐字节同值；层外种子区外两者
    //   全同、种子区内才分叉）。own-layer 语义要求层自身像素（透明底），修产品另立分支，
    //   本判据不断言改动、只等产品分支落地后复绿。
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
    // **第四轮注（Y26，线性光合成）**：服务端按线性光合成图层（brush_stroke 响应
    // applied.color_space="linear" 佐证；盒上像素图实测：线性光 Normal 精确命中 893/1155，
    // 余下全部在 ±1 内、平均 0.08；现行 sRGB 直色平均差 22.52、最大 67；1723 个不透明像素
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
    //   仍比真实分歧量级小一个数量级以上（同文件旧比法参考值最大通道差 215；去门面 base 的变异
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
  //     (u32::from(channel) * 32767).checked_div(alpha15).map(|v| (v.min(32767) >> 7) as u8)
  // 当时的实测也显示它"没改变计数" —— 原因就是门面输出**全零**（alpha 全 0），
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
  // 而服务端算的是**权威区域**；业界做法是"本地只给包得住它的提示区、以服务端为准"。
  // 所以这里不要求两份算式相同，而要**关系成立**：服务端的区域必须被本地框包住。
  // （本地框算式 = 点的 bbox ± (size/2+4)，再 floor/ceil —— 与查看器 `liveRegion` 一致。）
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
  const covers = clientBox.x <= region.x && clientBox.y <= region.y
    && clientBox.x + clientBox.w >= region.x + region.w
    && clientBox.y + clientBox.h >= region.y + region.h;
  if (!covers) {
    allEqual = false;
    console.log(`      ✗ 本地框没包住服务端区域：本地 ${JSON.stringify(clientBox)} vs 服务端 ${JSON.stringify(region)}`);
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
