#!/usr/bin/env node
import { sleep } from "./lib/criteria-harness.mjs";
import { readFileSync, existsSync } from "node:fs";

const origin = (process.argv[2] || "https://yanshi-online.wangda.today").replace(/\/+$/, "");
const SOURCE_DIR = "assets/showcase";
const PAGE = "web/index.html";
const ATTEMPTS = 5;
const RETRY_MS = 3000;

const html = readFileSync(PAGE, "utf8");
const NAMES = [...new Set([...html.matchAll(/src="showcase\/([^"?#]+)"/g)].map((m) => m[1]))];
if (!NAMES.length) {
  console.error(`❌ 判不了：${PAGE} 里找不到 src="showcase/…" ⇒ 名单提取坏了（不是线上内容错）⇒ 退出码 3`);
  process.exit(3);
}

const isPng = (bytes) =>
  bytes.length > 8 &&
  bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47;
// 展示目录里也有绘画过程视频（.mp4）⇒ 魔数按扩展名判，不许拿 PNG 标准卡视频
const magicOk = (name, bytes) => {
  if (name.endsWith(".mp4")) {
    return bytes.length > 8 &&
      bytes[4] === 0x66 && bytes[5] === 0x74 && bytes[6] === 0x79 && bytes[7] === 0x70; // ftyp
  }
  if (name.endsWith(".jpg")) {
    return bytes.length > 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff;
  }
  return isPng(bytes);
};

const failures = [];
for (const name of NAMES) {
  const local = `${SOURCE_DIR}/${name}`;
  if (!existsSync(local)) {
    console.error(`❌ 判不了：本地缺 ${local} ⇒ 退出码 3`);
    process.exit(3);
  }
  const localBytes = readFileSync(local).length;
  const url = `${origin}/showcase/${name}`;
  let last = null;
  let networkOnly = true;
  for (let attempt = 1; attempt <= ATTEMPTS; attempt += 1) {
    try {
      const response = await fetch(url, { redirect: "follow" });
      const bytes = new Uint8Array(await response.arrayBuffer());
      last = { status: response.status, bytes };
      networkOnly = false;
      if (response.status === 200 && magicOk(name, bytes) && bytes.length === localBytes) break;
    } catch (error) {
      last = { error };
    }
    if (attempt < ATTEMPTS) await sleep(RETRY_MS);
  }
  if (networkOnly) {
    console.error(
      `❌ 判据自身的求值失败（不是内容问题）⇒ 连不上 ${url}（试了 ${ATTEMPTS} 次）：` +
        `${last?.error?.message} ⇒ 退出码 3`,
    );
    process.exit(3);
  }
  const bytes = last.bytes;
  const ok = last.status === 200 && magicOk(name, bytes) && bytes.length === localBytes;
  console.log(
    `  ${ok ? "✓" : "✗"} ${url} ⇒ HTTP ${last.status}｜${bytes.length} 字节（本地 ${localBytes} ✓）` +
      (magicOk(name, bytes) ? "" : "｜**魔数不对**（SPA 回落成 index.html ⇒ 这个文件没部署上去）✗"),
  );
  if (!ok) failures.push(`${name}：HTTP ${last.status}｜线上 ${bytes.length} 字节 vs 本地 ${localBytes} ✓`);
}

if (failures.length) {
  console.error(`❌ 线上作品展示图 ${failures.length} 处不对（这是**CD 失败** ✓）：`);
  for (const item of failures) console.error(`   · ${item}`);
  process.exit(1);
}
console.log(
  `✓ 线上 ${NAMES.length} 个展示文件都取到了：HTTP 200 ＋ 魔数合法 ＋ 字节数与 assets/showcase/ 逐值相同 ✓（${origin} ✓）`,
);
