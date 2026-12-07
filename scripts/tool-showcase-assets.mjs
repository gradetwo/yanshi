#!/usr/bin/env node
//
//
//
//
//
// 用法：node scripts/tool-showcase-assets.mjs [base-url]
installUncaughtGuard();
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
import { readFileSync, existsSync, statSync } from "node:fs";
import { spawnSync } from "node:child_process";

const SHOWCASE = [
  "degas-backstage-oil.png",
  "degas-four-dancers-oil.png",
];
const MAX_BYTES = 400 * 1024; // 900px 展示副本的量级 ✓（原图 6–25 MB ✗）
const SOURCE_DIR = "assets/showcase";
const WEB_DIR = "web/showcase";
const readers = ["README.md", "README.zh-CN.md"];
const sources = [
  ["crates/yanshi-http/src/viewer.rs", "showcase/"],   // 单一源 ✓（服务端页面）
  ["web/index.html", "showcase/"],                      // 导出产物 ✓（故意入库的那一份）
];

/// 只读 PNG 头 ✓（签名 ＋ IHDR 的宽高 ✓）—— **不引依赖** ✓，与 `tool-tileable-textures` 同一手法 ✓。
const pngInfo = (path) => {
  const bytes = readFileSync(path);
  const signature = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  for (let i = 0; i < signature.length; i += 1) if (bytes[i] !== signature[i]) return null;
  const width = bytes.readUInt32BE(16);
  const height = bytes.readUInt32BE(20);
  return { width, height, bytes: bytes.length };
};

const bad = [];
for (const name of SHOWCASE) {
  const path = `${SOURCE_DIR}/${name}`;
  if (!existsSync(path)) {
    bad.push(`${path} 不存在`);
    continue;
  }
  const size = statSync(path).size;
  const info = pngInfo(path);
  if (!info) {
    bad.push(`${path} 不是合法 PNG（签名不对）`);
    continue;
  }
  if (info.width < 600 || info.height < 600) {
    bad.push(`${path} 只有 ${info.width}×${info.height} ⇒ 展示副本不该这么小`);
  }
  if (size > MAX_BYTES) {
    bad.push(`${path} 有 ${(size / 1024).toFixed(0)} KB > ${MAX_BYTES / 1024} KB ⇒ 展示副本不该这么大`);
  }
  console.log(`  ${name}：${info.width}×${info.height}｜${(size / 1024).toFixed(0)} KB ✓`);
  for (const reader of readers) {
    if (!existsSync(reader)) {
      bad.push(`${reader} 不存在`);
      continue;
    }
    const text = readFileSync(reader, "utf8");
    if (!text.includes(`web/showcase/${name}`)) bad.push(`${reader} 没有引用 ${path}`);
  }
  for (const [file, prefix] of sources) {
    if (!existsSync(file)) {
      bad.push(`${file} 不存在`);
      continue;
    }
    if (!readFileSync(file, "utf8").includes(`${prefix}${name}`)) {
      bad.push(`${file} 没有引用 ${prefix}${name}`);
    }
  }
}

const base = (process.argv[2] || "").replace(/\/+$/, "");
if (base) {
  for (const name of SHOWCASE) {
    let status = 0;
    let bytes = 0;
    try {
      const reply = await fetch(`${base}/showcase/${name}`);
      status = reply.status;
      bytes = (await reply.arrayBuffer()).byteLength;
    } catch (error) {
      bad.push(`取不到 ${base}/showcase/${name}（${error.message}）`);
      continue;
    }
    const local = statSync(`${SOURCE_DIR}/${name}`).size;
    console.log(`  GET /showcase/${name} ⇒ HTTP ${status}｜${bytes} 字节（本地 ${local} ✓）`);
    if (status !== 200) bad.push(`服务端发不出 ${name}（HTTP ${status} ✗）⇒ 页面会是裂图 ✗`);
    else if (bytes !== local) bad.push(`${name} 服务端发的字节数 ${bytes} ≠ 本地 ${local} ✗`);
  }
} else {
  console.log("  （没给 base-url ⇒ 跳过第 ④ 条 HTTP 自检 ✓；CI 里会给 ✓）");
}

console.log("");
console.log("⑤ 反向：三处引用的每一张都必须**在**（README 那一份还要**被 git 跟踪**）：");
const tracked = (() => {
  const r = spawnSync("git", ["ls-files", "web/showcase"], { encoding: "utf8" });
  if (r.error || r.status !== 0) return null;
  return new Set(r.stdout.split("\n").filter(Boolean));
})();
if (tracked === null) {
  console.error("  ⊘ 拿不到 `git ls-files web/showcase` ⇒ 第 ⑤ 条无法判定（判据前提不成立，不是产品失败）");
  process.exit(3);
}
const namesIn = (file) => (existsSync(file)
  ? [...new Set([...readFileSync(file, "utf8").matchAll(/showcase\/([A-Za-z0-9._-]+\.png)/g)].map((m) => m[1]))]
  : []);
let reverseChecked = 0;
for (const reader of readers) {
  if (!existsSync(reader)) { bad.push(`${reader} 不存在`); continue; }
  for (const name of namesIn(reader)) {
    reverseChecked += 1;
    const at = `web/showcase/${name}`;
    if (!existsSync(at)) bad.push(`${reader} 引用了 ${at} ⇒ 文件不在 ⇒ GitHub 上就是裂图 ✗`);
    else if (!tracked.has(at)) bad.push(`${reader} 引用了 ${at} ⇒ 文件在但**没被 git 跟踪** ✗ 远端照样 404 ✓（见 .gitignore 第 68 行的理由 ✓）`);
    else console.log(`  ${reader} → ${at} 在且已跟踪 ✓（${(statSync(at).size / 1048576).toFixed(1)} MB ⇒ 只报不判红 ✓）`);
  }
}
for (const [file] of sources) {
  for (const name of namesIn(file)) {
    reverseChecked += 1;
    for (const dir of [SOURCE_DIR, WEB_DIR]) {
      if (!existsSync(`${dir}/${name}`)) {
        bad.push(`${file} 的页面引用了 ${name} ⇒ 但 ${dir}/${name} 不在（服务端读 assets/、静态站读 web/ ✗ 缺一个就有一侧裂图 ✓）`);
      }
    }
  }
}
if (reverseChecked === 0) {
  bad.push("第 ⑤ 条一条都没查到 ⇒ 三处里**一张图都没引用**✓ 那本判据已空转（这不是产品通过 ✗）");
}

if (bad.length) {
  console.error(`❌ 作品展示资产有 ${bad.length} 处问题：`);
  for (const item of bad) console.error(`   · ${item}`);
  console.error("   ⇒ 三处（README×2 ＋ 首页）用的是**同一个相对路径** ⇒ 改名／删图／漏跟踪都会让它静默变裂图 ✗");
  process.exit(1);
}
console.log(`✓ 展示图资产：名单 ${SHOWCASE.length} 张都在且 ≤400 KB｜反向查到 ${reverseChecked} 处引用，全部存在（web/showcase 已跟踪 ${tracked.size} 个 ✓）✓`);
