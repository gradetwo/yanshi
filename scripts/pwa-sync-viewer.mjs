#!/usr/bin/env node
import { rmSync, cpSync, copyFileSync, existsSync, readdirSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";

const SRC = "crates/yanshi-http/assets";
const DST = "web";

import { setStamp } from "./pwa-stamp.mjs";
const stampFiles = [
  "viewer-app.js", "viewer.css", "index.html", "i18n.js",
  "mp4-lite.js", "webm-lite.js", "timelapse-local.js",
  "api-local.js", "brush-local.js", "store.js",
  "wasm/yanshi_wasm.js", "wasm/yanshi_wasm_bg.wasm",
];
const BUILD_STAMP = (() => {
  const h = createHash("sha256");
  for (const f of stampFiles) {
    try {
      const normalized = setStamp(
        setStamp(readFileSync(join(DST, f), "utf8"), "yanshi-shell", "__BUILD_ID__"),
        "yanshi-online", "__BUILD_STAMP__");
      h.update(f + "\u0000" + normalized);
    } catch {
      h.update(f + "\u0000missing");
    }
  }
  const hex = h.digest("hex").slice(0, 12);
  const n = BigInt("0x" + hex) % 10000000000000n;
  return n.toString().padStart(13, "0");
})();

const FILES = [
  "viewer-app.js",
  "viewer.css",
  "i18n.js",
  "mp4-lite.js",
  "webm-lite.js",
  "timelapse-local.js",
  "service-worker.js",
  "api-local.js",
  "store.js",
  "brush-local.js",
];

if (!existsSync(SRC)) {
  console.error(`✗ 找不到现有 viewer 的源 ${SRC} ⇒ **∴ 不许**另造一份 ✗**`);
  process.exit(2);
}
const MEDIUM_PRE = "assets/mediums";
const mediumReady = existsSync(MEDIUM_PRE)
  ? readdirSync(MEDIUM_PRE).filter((f) => f.endsWith(".wasm")).length
  : 0;
if (mediumReady === 0) {
  console.error("✗ 找不到介质插件产物（" + MEDIUM_PRE + "/*.wasm）⇒ 拒绝开始同步");
  console.error("  先构建：cargo build --release --target wasm32-unknown-unknown \\");
  console.error("    -p yanshi-medium-oil -p yanshi-medium-watercolor -p yanshi-medium-marker \\");
  console.error("    -p yanshi-medium-pencil -p yanshi-medium-pixel -p yanshi-medium-example");
  console.error("  再跑：node scripts/mediums-sync.mjs");
  console.error("  ⇒ 现在**一个文件都还没改** ✓（半同步会让 web/ 与源分叉 ✗）");
  process.exit(1);
}
mkdirSync(DST, { recursive: true });
let copied = 0;
for (const f of FILES) {
  const from = join(SRC, f);
  if (!existsSync(from)) { console.warn(`  （跳过缺失项 ${f} ✓）`); continue; }
  copyFileSync(from, join(DST, f));
  copied += 1;
}
const main = join(DST, "viewer-app.js");
if (!existsSync(main) || statSync(main).size === 0) {
  console.error("✗ 主前端未同步 ⇒ **∴ 该 PWA 没有界面 ✗**");
  process.exit(1);
}
console.log(`✓ 已同步 ${copied} 个文件 ⇒ ${DST}（viewer-app.js ${(statSync(main).size / 1024).toFixed(0)} KiB ✓）`);

import { execFileSync } from "node:child_process";
import { renameSync } from "node:fs";
const tripleDirs = (() => {
  const out = [];
  for (const root of [process.env.CARGO_TARGET_DIR, "target"].filter(Boolean)) {
    if (!existsSync(root)) continue;
    for (const e of readdirSync(root, { withFileTypes: true })) {
      if (e.isDirectory() && /-unknown-|-apple-|-pc-/.test(e.name)) out.push(join(root, e.name, "release"));
    }
  }
  return out;
})();
const targetDirs = [
  process.env.YANSHI_SERVE_BIN ? null : null,
  ...tripleDirs,
  process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, "release") : null,
  process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, "debug") : null,
  "target/release",
  "target/debug",
].filter(Boolean);
if (process.env.YANSHI_SERVE_BIN) targetDirs.unshift(process.env.YANSHI_SERVE_BIN);
  const binMtime = (dir) => {
    const cand = dir.endsWith("yanshi-serve") ? dir : join(dir, "yanshi-serve");
    try { return statSync(cand).mtimeMs; } catch { return -1; }
  };
  const explicitBin = process.env.YANSHI_SERVE_BIN;
  {
    const auto = targetDirs.filter((d) => d !== explicitBin);
    auto.sort((a, b) => binMtime(b) - binMtime(a));
    targetDirs.length = 0;
    if (explicitBin) targetDirs.push(explicitBin);
    targetDirs.push(...auto);
  }
const tmp = join(DST, ".index.export.html");
const triedBins = [];
const skippedBins = [];
let bin = null;
for (const dir of targetDirs) {
  const cand = dir.endsWith("yanshi-serve") ? dir : join(dir, "yanshi-serve");
  if (!existsSync(cand)) {
    skippedBins.push(cand);
    continue;
  }
  try {
    execFileSync(cand, ["--export-viewer-html", tmp], { stdio: "pipe", timeout: 90_000 });
    bin = cand;
    break;
  } catch (e) {
    const msg = `${e.stderr ?? ""}${e.stdout ?? ""}${e.message ?? ""}`;
    triedBins.push({
      cand,
      stale: /未知参数|unknown argument/i.test(msg),
      why: msg.split("\n").find((x) => x.trim()) ?? "",
    });
  }
}
if (process.env.YANSHI_SERVE_DEBUG || !bin) {
  console.log(`  候选二进制：共 ${targetDirs.length} 个`);
  for (const s of skippedBins) console.log(`    · 跳过（不存在）${s}`);
  for (const t of triedBins) {
    console.log(`    · 试过${t.stale ? "（旧，不支持 --export-viewer-html）" : "（运行失败）"} ${t.cand}`);
    if (t.why && !t.stale) console.log(`        原因：${t.why.slice(0, 120)}`);
  }
}
if (!bin && triedBins.length > 0) {
  console.error("✗ 找不到能导出静态页的 yanshi-serve");
  for (const t of triedBins) {
    console.error(`   试过 ${t.cand}${t.stale ? "（**不支持 --export-viewer-html ⇒ 是旧的**）" : ""}`);
  }
  if (triedBins.some((t) => t.stale)) {
    console.error("  修复：先重建二进制，再跑本步骤：");
    console.error("      cargo build --release -p yanshi-server");
  }
  process.exit(1);
}
if (!bin) {
  if (!process.argv.includes("--allow-missing-server")) {
    console.error("✗ 未找到 yanshi-serve ⇒ **无法导出静态页**（**不许静默跳过** ✗）");
    console.error("   ⇒ 修：cargo build -p yanshi-http --bin yanshi-serve");
    console.error("   ⇒ 或：只想同步 viewer 时加 --allow-missing-server（**本地用 ✓）");
    process.exit(1);
  } else {
    console.warn("  ⚠️ 未找到 yanshi-serve ⇒ 跳过静态页导出 ✗（web/index.html 保持现状 ✓）");
  }
} else {
  console.log(`  静态页导出用的二进制：${bin} ✓`);
  const tmp = join(DST, ".index.export.html");
  execFileSync(bin, ["--export-viewer-html", tmp], { stdio: "pipe", timeout: 90_000 });
  const size = statSync(tmp).size;
  if (size < 1000) {
    console.error(`✗ 导出的页面只有 ${size} 字节 ⇒ **∴ 疑似失败 ✗**`);
    process.exit(1);
  }
  const html = readFileSync(tmp, "utf8");
  const INJECT = join(DST, "pwa-inject.html");
  if (!existsSync(INJECT)) {
    console.error("✗ 缺少注入片段 web/pwa-inject.html ⇒ **∴ PWA 的 /api/* 会 404 ✗**");
    process.exit(1);
  }
  const snippet = readFileSync(INJECT, "utf8");
  if (!html.includes("</body>")) {
    console.error("✗ 导出的页面里没有 </body> ⇒ **∴ 无法注入 ✗**");
    process.exit(1);
  }
const metaTag = html.match(/<meta\s+charset[^>]*>/i);
const headTag = html.indexOf("<head>");
let injected;
if (metaTag) {
  const at = metaTag.index + metaTag[0].length;
  injected = html.slice(0, at) + String.fromCharCode(10) + snippet + html.slice(at);
} else if (headTag >= 0) {
  injected = html.slice(0, headTag + 6) + String.fromCharCode(10) + snippet + html.slice(headTag + 6);
} else {
  injected = html.replace("</body>", snippet + String.fromCharCode(10) + "</body>");
  console.warn("  WARN: page has no <head> tag, sentinel falls back to before </body>");
}
const finalMeta = injected.match(/<meta\s+charset[^>]*>/i);
if (!finalMeta) {
  console.error("✗ 合成后的 index.html 没有 <meta charset> ⇒ 拒绝写出（编码声明缺失）");
  process.exit(1);
}
const metaByteOffset = Buffer.byteLength(injected.slice(0, finalMeta.index), "utf8");
if (metaByteOffset >= 1024) {
  console.error(`✗ 合成后的 index.html 里 <meta charset> 在字节偏移 ${metaByteOffset}，超出预扫描窗口 1024 ⇒ 拒绝写出`);
  process.exit(1);
}
  writeFileSync(join(DST, "index.html"), injected);
  console.log(`✓ 已注入本地接管脚本 ⇒ web/index.html（注入 ${snippet.length} 字节 ✓）`);
  console.log(`✓ 静态页已由服务端导出 ⇒ web/index.html（${(size / 1024).toFixed(0)} KiB ✓）`);
}

const BRUSHPREVIEW_SRC = "assets/brush-previews";
const BRUSHPREVIEW_DST = join(DST, "brush-previews");
if (existsSync(BRUSHPREVIEW_SRC)) {
  rmSync(BRUSHPREVIEW_DST, { recursive: true, force: true });
  cpSync(BRUSHPREVIEW_SRC, BRUSHPREVIEW_DST, { recursive: true });
  let pn = 0;
  const pwalk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.isDirectory()) pwalk(join(dir, e.name));
      else pn += 1;
    }
  };
  pwalk(BRUSHPREVIEW_DST);
  console.log("  OK: 已同步笔刷预览 " + pn + " 个 ⇒ " + BRUSHPREVIEW_DST);
} else {
  console.warn("  WARN: 找不到 assets/brush-previews ⇒ 跳过笔刷预览同步");
}

const SAMPLES_SRC = "assets/samples";
const SAMPLES_DST = join(DST, "samples");
if (existsSync(SAMPLES_SRC)) {
  rmSync(SAMPLES_DST, { recursive: true, force: true });
  cpSync(SAMPLES_SRC, SAMPLES_DST, { recursive: true });
  let sn = 0;
  const swalk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.isDirectory()) swalk(join(dir, e.name));
      else sn += 1;
    }
  };
  swalk(SAMPLES_DST);
  console.log("  OK: 已同步示例资源 " + sn + " 个 ⇒ " + SAMPLES_DST);
} else {
  console.warn("  WARN: 找不到 assets/samples ⇒ 跳过示例资源同步");
}

const BRAND_SRC = "assets/brand";
const BRAND_DST = join(DST, "brand");
if (existsSync(BRAND_SRC)) {
  rmSync(BRAND_DST, { recursive: true, force: true });
  cpSync(BRAND_SRC, BRAND_DST, { recursive: true });
  let bn = 0;
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.isDirectory()) walk(join(dir, e.name));
      else bn += 1;
    }
  };
  walk(BRAND_DST);
  console.log("  OK: 已同步品牌资产 " + bn + " 个 ⇒ " + BRAND_DST);
} else {
  console.warn("  WARN: 找不到 assets/brand ⇒ 跳过品牌资产同步（页面图标会缺）");
}

const BRUSH_SRC = "assets/brushes";
const BRUSH_DST = join(DST, "brushes");
if (!existsSync(BRUSH_SRC)) {
  console.warn("  WARN: 找不到 assets/brushes ⇒ 跳过笔刷同步（笔触在 PWA 里会失败）");
} else {
  mkdirSync(BRUSH_DST, { recursive: true });
  let n = 0;
  for (const f of readdirSync(BRUSH_SRC)) {
    if (!f.endsWith(".myb")) continue;
const dstName = f.replace(/%/g, "_pct_").replace(/#/g, "_n_");
        copyFileSync(join(BRUSH_SRC, f), join(BRUSH_DST, dstName));
    n += 1;
  }
  if (n === 0) { console.error("ERROR: 一支笔刷都没同步 ⇒ PWA 无法落笔"); process.exit(1); }
  console.log("OK: 已同步 " + n + " 支笔刷 ⇒ " + BRUSH_DST);
}

const MEDIUM_SRC = "assets/mediums";
const MEDIUM_DST = join(DST, "mediums");
if (existsSync(MEDIUM_SRC)) {
  mkdirSync(MEDIUM_DST, { recursive: true });
  let m = 0;
  for (const f of readdirSync(MEDIUM_SRC)) {
    if (!f.endsWith(".wasm")) continue;
    copyFileSync(join(MEDIUM_SRC, f), join(MEDIUM_DST, f));
    m += 1;
  }
  if (m === 0) { console.error("ERROR: 一个介质插件都没同步 => PWA 的油画与水彩会 404"); process.exit(1); }
  console.log("OK: 已同步 " + m + " 个介质插件 => " + MEDIUM_DST);
} else {
  console.warn("WARN: 找不到 assets/mediums => 先跑 node scripts/mediums-sync.mjs");
}
const SHOWCASE_SRC = "assets/showcase";
const SHOWCASE_DST = join(DST, "showcase");
if (!existsSync(SHOWCASE_SRC)) {
  console.warn("  WARN: 找不到 assets/showcase ⇒ 跳过作品展示图同步（页面里的展示图会取不到）");
} else {
  mkdirSync(SHOWCASE_DST, { recursive: true });
  const showcaseNames = readdirSync(SHOWCASE_SRC).filter((f) => f.endsWith(".png"));
  for (const f of showcaseNames) copyFileSync(join(SHOWCASE_SRC, f), join(SHOWCASE_DST, f));
  if (showcaseNames.length === 0) {
    console.warn("  WARN: assets/showcase 里没有 .png ⇒ 本次同步 0 张（离线首页会是裂图 ✗）");
  }
  const showcaseExtras = readdirSync(SHOWCASE_DST).filter((f) => !showcaseNames.includes(f));
  console.log(`  OK: 本次同步作品展示图 ${showcaseNames.length} 张 => web/showcase` +
    (showcaseExtras.length ? `（另有 ${showcaseExtras.length} 张仓库自带：${showcaseExtras.join(", ")} ✓ 故意入库 ⇒ 不清除 ✓）` : ""));
}

const PALETTE_SRC = "assets/palettes";
const PALETTE_DST = join(DST, "palettes");
const FONT_SRC = "assets/fonts";
const FONT_DST = join(DST, "fonts");
if (!existsSync(FONT_SRC)) {
  console.warn("  WARN: 找不到 assets/fonts ⇒ 跳过预置字体（离线时 @font-face 会 404 ⇒ 静默回退 ✗）");
} else {
  const fontNames = readdirSync(FONT_SRC).filter((n) => n.endsWith(".ttf") || n.endsWith(".woff2"));
  rmSync(FONT_DST, { recursive: true, force: true });
  mkdirSync(FONT_DST, { recursive: true });
  for (const f of fontNames) copyFileSync(join(FONT_SRC, f), join(FONT_DST, f));
  if (fontNames.length === 0) {
    console.warn("  WARN: assets/fonts 里没有 .ttf/.woff2 ⇒ 本次同步 0 个字体（web/fonts 现在是空目录 ✗ 离线字体不会生效）");
  }
  console.log(`  OK: 本次同步预置字体 ${fontNames.length} 个 => web/fonts`);
}

const TEXTURE_SRC = "assets/textures";
const TEXTURE_DST = join(DST, "textures");
const assetIndex = { palette: [], texture: [], brush: [], medium: [] };
const copyKind = (src, dst, key) => {
  if (!existsSync(src)) { console.warn("  WARN: 找不到 " + src + " => 跳过"); return; }
  rmSync(dst, { recursive: true, force: true });
  cpSync(src, dst, { recursive: true });
  for (const f of readdirSync(dst)) {
    const full = join(dst, f);
    try { if (!statSync(full).isFile()) continue; } catch { continue; }
    assetIndex[key].push({ name: f, bytes: statSync(full).size });
  }
  console.log("  OK: 已同步 " + key + " 资产 " + assetIndex[key].length + " 个 => " + dst);
};
copyKind(PALETTE_SRC, PALETTE_DST, "palette");
copyKind(TEXTURE_SRC, TEXTURE_DST, "texture");
for (const [src, key] of [[join(DST, "brushes"), "brush"], [join(DST, "mediums"), "medium"]]) {
  if (!existsSync(src)) continue;
  for (const f of readdirSync(src)) {
    const full = join(src, f);
    try { if (!statSync(full).isFile()) continue; } catch { continue; }
    assetIndex[key].push({ name: f, bytes: statSync(full).size });
  }
}
writeFileSync(join(DST, "assets-index.json"), JSON.stringify(assetIndex));
console.log("  OK: 资产索引 => " + join(DST, "assets-index.json") +
  "（palette " + assetIndex.palette.length + "｜texture " + assetIndex.texture.length +
  "｜brush " + assetIndex.brush.length + "｜medium " + assetIndex.medium.length + "）");

  for (const file of ["service-worker.js", "viewer-app.js", "index.html"]) {
    try {
      const target = join(DST, file);
      let text = readFileSync(target, "utf8");
      text = setStamp(text, "yanshi-shell", BUILD_STAMP);
      writeFileSync(target, text);
      console.log("  OK: " + file + " 的 yanshi-shell- 戳 ⇒ " + BUILD_STAMP);
    } catch (e) {
      console.warn("  WARN: 未能给 " + file + " 打 yanshi-shell- 戳：" + e.message);
    }
  }