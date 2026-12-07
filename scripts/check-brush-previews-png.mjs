#!/usr/bin/env node
//
//
//
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const DIR = "assets/brush-previews";
const INDEX = join(DIR, "index.json");
const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const problems = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? `（${detail}）` : ""}`);
  if (!ok) problems.push(label);
};

if (!existsSync(INDEX)) {
  console.error(`⊘ 不可判：${INDEX} 不存在（先跑 node scripts/generate-brush-previews.mjs <base>）`);
  process.exit(3);
}
const index = JSON.parse(readFileSync(INDEX, "utf8"));
const files = index.files && typeof index.files === "object" ? index.files : null;
if (!files) {
  console.error(`⊘ 不可判：${INDEX} 里没有 files 映射`);
  process.exit(3);
}
const names = Object.keys(files);
check(names.length > 0, "index.files 非空", `${names.length} 支笔刷`);

const missing = [];
const notPng = [];
const zeroSize = [];
for (const brush of names) {
  const rel = files[brush];
  const path = join(DIR, rel);
  if (!existsSync(path)) { missing.push(rel); continue; }
  const buf = readFileSync(path);
  if (buf.length < 24 || !buf.subarray(0, 8).equals(PNG_MAGIC)) { notPng.push(`${rel}（${buf.length} 字节）`); continue; }
  // IHDR 紧跟 8 字节签名 + 4 字节长度 + 4 字节类型
  const width = buf.readUInt32BE(16);
  const height = buf.readUInt32BE(20);
  if (!(width > 0 && height > 0)) zeroSize.push(`${rel}（${width}×${height}）`);
}

check(missing.length === 0, "每支笔刷的缩略图文件都存在", missing.length ? `缺 ${missing.length}：${missing.slice(0, 3).join(", ")}` : "全部命中");
check(notPng.length === 0, "每张缩略图都是 PNG（magic 正确）", notPng.length ? `${notPng.length} 张不是：${notPng.slice(0, 3).join(", ")}` : `${names.length} 张`);
check(zeroSize.length === 0, "每张 PNG 的宽高都 > 0", zeroSize.length ? zeroSize.slice(0, 3).join(", ") : "全部有效");

const onDisk = readdirSync(DIR).filter((f) => f.endsWith(".png"));
const registered = new Set(Object.values(files));
const orphans = onDisk.filter((f) => !registered.has(f));
check(orphans.length === 0, "目录里没有未登记的 .png（孤儿）", orphans.length ? `${orphans.length}：${orphans.slice(0, 3).join(", ")}` : `${onDisk.length} 张全部登记`);

if (problems.length) {
  console.log(`  ✗ ${problems.length} 项没成立（笔刷库缩略图）`);
  process.exit(1);
}
console.log("  ✓ 笔刷库缩略图：全部是真 PNG、宽高有效、与 index.json 一一对应");
process.exit(0);
