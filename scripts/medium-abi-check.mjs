//
// 检查的是设计 11.1 的**插件边界**：
//

import { readdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

const MEDIUM_DIR = "assets/mediums";
const undecidable = (reason) => {
  console.log(`  ⊘ 不可判：${reason}`);
  process.exit(3);
};

let paths = process.argv.slice(2).filter((name) => name.endsWith(".wasm"));
if (paths.length === 0) {
  let names;
  try {
    names = readdirSync(MEDIUM_DIR);
  } catch (error) {
    undecidable(`读不到 ${MEDIUM_DIR}/（${error.code}）⇒ 先构建介质插件再跑 node scripts/mediums-sync.mjs`);
  }
  paths = names
    .filter((name) => name.endsWith(".wasm"))
    .sort()
    .map((name) => join(MEDIUM_DIR, name));
}
if (paths.length === 0) {
  undecidable(`${MEDIUM_DIR}/ 下没有 .wasm（先构建介质插件，再跑 node scripts/mediums-sync.mjs）`);
}

let failed = 0;
for (const path of paths) {
  if ((await checkOne(path)) !== 0) failed += 1;
}
if (failed > 0) {
  console.log(`  ❌ ${failed}/${paths.length} 个介质插件不合格`);
  process.exit(1);
}
console.log(`  ✅ ${paths.length} 个介质插件 ABI 契约全部通过`);

async function checkOne(path) {
  let bytes;
  try {
    bytes = await readFile(path);
  } catch (error) {
    if (error.code === "ENOENT") {
      undecidable(`找不到 ${path} ⇒ 先构建介质插件再跑 node scripts/mediums-sync.mjs`);
    }
    throw error;
  }
  const module = await WebAssembly.compile(bytes);
  const imports = WebAssembly.Module.imports(module);
  const problems = [];
  if (imports.length !== 0) {
    problems.push(`插件不应导入任何宿主函数（实际 ${imports.length} 个：${imports.map((i) => i.name).join(", ")}）`);
  }

  const api = (await WebAssembly.instantiate(module, {})).exports;
  for (const name of ["yanshi_abi_version", "yanshi_max_dab", "yanshi_dab_ptr", "yanshi_dab"]) {
    if (typeof api[name] !== "function") problems.push(`缺少导出函数 ${name}`);
  }
  if (problems.length > 0) return report(path, bytes, imports, 0, 0, {}, problems);

  const abi = api.yanshi_abi_version();
  const maxDab = api.yanshi_max_dab();
  const size = Math.min(16, maxDab);
  const view = () => new Uint8Array(api.memory.buffer, api.yanshi_dab_ptr(), size * size * 4);
  const stats = {};

  if (typeof api.yanshi_input_ptr === "function") {
    const floats = api.yanshi_input_len() / 4;
    new Float32Array(api.memory.buffer, api.yanshi_input_ptr(), Math.max(floats, 10))
      .set([1, 0, 0, 1, 0, 0, 0, 1, 1, 0], 0);
  }

  api.yanshi_dab(1234, size, 1000);
  const first = Uint8Array.from(view());
  api.yanshi_dab(1234, size, 1000);
  const second = view();
  stats.sameSeed = first.reduce((n, byte, i) => n + (byte === second[i] ? 0 : 1), 0);
  if (stats.sameSeed !== 0) problems.push(`同 seed 必须逐字节一致（差异字节 ${stats.sameSeed}）`);
  api.yanshi_dab(4321, size, 1000);
  const third = view();
  stats.crossSeed = first.reduce((n, byte, i) => n + (byte === third[i] ? 0 : 1), 0);
  const seedIndependent = path.includes("pixel");
  if (seedIndependent) {
    if (stats.crossSeed !== 0) {
      problems.push(`像素笔刷不该依赖 seed（不同 seed 差异 ${stats.crossSeed} 字节，须为 0）`);
    }
  } else if (stats.crossSeed === 0) {
    problems.push("不同 seed 应产生不同结果（随机性必须由 seed 驱动）");
  }

  stats.capped = api.yanshi_dab(1, maxDab + 32, 1000);
  if (stats.capped > maxDab * maxDab * 4) {
    problems.push(`超限请求应被限制在 ${maxDab * maxDab * 4} 字节内，实际 ${stats.capped}`);
  }

  if (abi >= 2) {
    stats.v2 = {};
    for (const name of ["yanshi_input_ptr", "yanshi_input_len"]) {
      if (typeof api[name] !== "function") problems.push(`ABI v2 需要导出 ${name}`);
    }
    if (typeof api.yanshi_input_ptr === "function") {
      const floats = api.yanshi_input_len() / 4;
      if (floats < 10) problems.push(`输入缓冲应至少 10 个 f32（实得 ${floats}）`);
      const input = new Float32Array(api.memory.buffer, api.yanshi_input_ptr(), Math.max(floats, 10));

      input.set([1, 0, 0, 1, 0, 0, 0, 1, 0, 1], 0);
      const emptyWritten = api.yanshi_dab(7, size, 1000);
      stats.v2.emptyLoadWritten = emptyWritten;
      if (emptyWritten !== 0) problems.push(`载墨为 0 时应写入 0 字节（实际 ${emptyWritten}）`);

      input.set([1, 0, 0, 1, 0, 1, 0, 1, 1, 1], 0);
      api.yanshi_dab(7, size, 1000);
      const mixed = Uint8Array.from(view());
      let greenish = 0;
      let reddish = 0;
      let inked = 0;
      for (let i = 0; i < mixed.length; i += 4) {
        if (mixed[i + 3] === 0) continue;
        inked += 1;
        if (mixed[i + 1] > mixed[i]) greenish += 1;
        if (mixed[i] > mixed[i + 1]) reddish += 1;
      }
      stats.v2.mixedGreen = greenish;
      stats.v2.mixedRed = reddish;
      if (inked === 0) problems.push("载墨充足时应落墨（实测没有）");
      const wetMedium = path.includes("oil") || path.includes("watercolor");
      if (wetMedium && greenish <= reddish) {
        problems.push(`湿介质在湿度 1 时应被目标色（绿）主导（绿 ${greenish} vs 红 ${reddish}）`);
      }
      if (!wetMedium && reddish <= greenish) {
        problems.push(`干介质不该把目标色拉上来（红 ${reddish} 应多于绿 ${greenish}）`);
      }

  // --- marker specific --------------------------------------------------------
  if (path.includes("marker")) {
    const size = 48;
    input.set([1, 0, 0, 1, 1, 1, 1, 1, 1, 0], 0);
    api.yanshi_dab(11, size, 1000);
    const nib = Uint8Array.from(view());
    let minX = size, maxX = -1, minY = size, maxY = -1;
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        if (nib[(y * size + x) * 4 + 3] > 8) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }
    const spanX = maxX - minX + 1;
    const spanY = maxY - minY + 1;
    const anisotropy = Math.max(spanX, spanY) / Math.max(1, Math.min(spanX, spanY));
    const dabWith = (dstAlpha) => {
      input.set([1, 0, 0, 1, 0.5, 0.5, 0.5, dstAlpha, 1, 0], 0);
      api.yanshi_dab(11, size, 1000);
      const dab = Uint8Array.from(view());
      let colour = 0;
      let count = 0;
      for (let i = 0; i < dab.length; i += 4) {
        if (dab[i + 3] === 0) continue;
        colour += dab[i] + dab[i + 1] + dab[i + 2];
        count += 1;
      }
      return { colour, count };
    };
    const onClean = dabWith(0);
    const onInked = dabWith(1);
    stats.marker = { anisotropy, spanX, spanY, onClean: onClean.colour, onInked: onInked.colour };
    if (anisotropy < 1.35) {
      problems.push(`平头笔尖应各向异性（实测 ${spanX}×${spanY}，比值 ${anisotropy.toFixed(2)}，须 ≥1.35）`);
    }
    if (onClean.count === 0) {
      problems.push("马克笔在载墨充足时没有落墨");
    } else if (!(onInked.colour < onClean.colour)) {
      problems.push(`马克笔在已有墨的目标上应更深（干净 ${onClean.colour} vs 已有墨 ${onInked.colour}）`);
    }
  }

  // --- pencil specific --------------------------------------------------------
  if (path.includes("pencil")) {
    const size = 48;
    const coverageAt = (pressure) => {
      input.set([0, 0, 0, 1, 1, 1, 1, 1, 1, 0], 0);
      api.yanshi_dab(5, size, pressure);
      const dab = Uint8Array.from(view());
      let sum = 0;
      for (let i = 3; i < dab.length; i += 4) sum += dab[i];
      return sum;
    };
    const light = coverageAt(120);
    const medium = coverageAt(500);
    const heavy = coverageAt(1000);
    stats.pencil = { light, medium, heavy };
    if (!(heavy > medium && medium > light)) {
      problems.push(`铅笔的深浅必须随压力单调增加（轻 ${light} / 中 ${medium} / 重 ${heavy}）`);
    }
    if (light >= heavy * 0.75) {
      problems.push(`轻压应明显比重压淡（轻 ${light} vs 重 ${heavy}）`);
    }
  }

      // --- pixel specific -------------------------------------------------------
      if (path.includes("pixel")) {
        input.set([0.2, 0.6, 0.9, 1, 1, 0, 0, 1, 1, 1]);
        api.yanshi_dab(3, size, 1000);
        const dab = Uint8Array.from(view());
        const levels = new Set();
        let exact = true;
        let inked = 0;
        for (let i = 0; i < dab.length; i += 4) {
          levels.add(dab[i + 3]);
          if (dab[i + 3] === 0) continue;
          inked += 1;
          if (dab[i] !== 51 || dab[i + 1] !== 153 || dab[i + 2] !== 230) exact = false;
        }
        stats.pixel = { levels: levels.size, exact, inked, seedIndependent };
        if (inked === 0) {
          problems.push("像素笔刷在载墨充足时没有落墨");
        }
        if (levels.size !== 1) {
          problems.push(`像素笔刷的 alpha 只应有一种取值（实测 ${levels.size} 种 ⇒ 有抗锯齿 ✗）`);
        }
        if (!exact) {
          problems.push("像素笔刷的颜色必须精确等于笔尖色（实测被混色或加噪 ✗）");
        }
      }

      // --- watercolour specific -------------------------------------------------
      if (path.includes("watercolor")) {
        const centre = Uint8Array.from(view());
        const n = size;
        let sumAll = 0;
        let sumInner = 0;
        let innerCount = 0;
        let sumOuter = 0;
        let outerCount = 0;
        for (let y = 0; y < n; y++) {
          for (let x = 0; x < n; x++) {
            const a = centre[(y * n + x) * 4 + 3];
            sumAll += a;
            const dx = x + 0.5 - n / 2;
            const dy = y + 0.5 - n / 2;
            const r = Math.hypot(dx, dy) / (n / 2);
            if (r < 0.45) { sumInner += a; innerCount += 1; }
            else if (r > 0.6 && r < 0.95) { sumOuter += a; outerCount += 1; }
          }
        }
        const meanAll = sumAll / (n * n);
        const meanInner = innerCount ? sumInner / innerCount : 0;
        const meanOuter = outerCount ? sumOuter / outerCount : 0;
        stats.watercolor = {
          meanAll: meanAll.toFixed(1),
          meanInner: meanInner.toFixed(1),
          meanOuter: meanOuter.toFixed(1),
        };
        if (meanAll > 180) {
          problems.push(`水彩应半透明（整体 alpha 均值 ${meanAll.toFixed(1)} 过高）`);
        }
        if (meanOuter <= meanInner) {
          problems.push(`水彩应有边缘沉积（外沿 ${meanOuter.toFixed(1)} 应深于中心 ${meanInner.toFixed(1)}）`);
        }
        let minRing = 255;
        let maxRing = 0;
        for (let k = 0; k < 72; k++) {
          const angle = (k / 72) * Math.PI * 2;
          const x = Math.round(n / 2 + Math.cos(angle) * n * 0.45);
          const y = Math.round(n / 2 + Math.sin(angle) * n * 0.45);
          if (x < 0 || y < 0 || x >= n || y >= n) continue;
          const a = centre[(y * n + x) * 4 + 3];
          minRing = Math.min(minRing, a);
          maxRing = Math.max(maxRing, a);
        }
        stats.watercolor.ringSpread = maxRing - minRing;
        if (maxRing - minRing < 20) {
          problems.push(`水彩边界应不规则（同半径上 alpha 起伏仅 ${maxRing - minRing}）`);
        }
      }
    }
  }

  return report(path, bytes, imports, abi, maxDab, stats, problems);
}

function report(path, bytes, imports, abi, maxDab, stats, problems) {
  console.log(`  插件：${path}（${(bytes.length / 1024).toFixed(1)}KB）｜imports ${imports.length}｜ABI ${abi}｜maxDab ${maxDab}`);
  if (stats.sameSeed !== undefined) {
    console.log(`  确定性：同 seed 差异 ${stats.sameSeed} 字节（须 0）｜不同 seed 差异 ${stats.crossSeed} 字节（须 >0）｜超限写入 ${stats.capped} 字节`);
  }
  if (stats.v2) {
    console.log(`  v2 上下文：载墨 0 时写入 ${stats.v2.emptyLoadWritten} 字节（须 0）｜湿度 1 时绿 ${stats.v2.mixedGreen} / 红 ${stats.v2.mixedRed}（须绿多）`);
  }
  if (stats.marker) {
    console.log(`  马克笔特征：各向异性 ${stats.marker.anisotropy.toFixed(2)}（${stats.marker.spanX}×${stats.marker.spanY}）｜已有墨处更深 ${stats.marker.onInked < stats.marker.onClean ? "✓" : "✗"}（干净 ${stats.marker.onClean} vs 已有墨 ${stats.marker.onInked}）`);
  }
  if (stats.pencil) {
    console.log(`  铅笔特征：压力 120/500/1000 的墨量 ${stats.pencil.light}/${stats.pencil.medium}/${stats.pencil.heavy}（须单调递增）`);
  }
  if (stats.pixel) {
    console.log(`  像素特征：alpha 取值 ${stats.pixel.levels} 种（须 1 种 = 完全不抗锯齿）｜颜色精确 ${stats.pixel.exact ? "✓" : "✗"}｜与 seed 无关 ${stats.pixel.seedIndependent ? "✓" : "✗"}`);
  }
  if (stats.watercolor) {
    console.log(`  水彩特征：整体 alpha ${stats.watercolor.meanAll}｜中心 ${stats.watercolor.meanInner} / 外沿 ${stats.watercolor.meanOuter}（须外沿更深）｜同半径起伏 ${stats.watercolor.ringSpread}（须 ≥20）`);
  }
  if (problems.length > 0) {
    console.log(`  ❌ ${path} 有 ${problems.length} 项不合格：`);
    for (const problem of problems) console.log(`     - ${problem}`);
    return 1;
  }
  console.log(`  ✅ ${path} ABI 契约通过（无 imports、${path.includes("pixel") ? "不依赖 seed（方形笔尖没有随机成分）" : "按 seed 确定"}、有配额${stats.v2 ? "、v2 上下文正确" : ""}）`);
  return 0;
}
