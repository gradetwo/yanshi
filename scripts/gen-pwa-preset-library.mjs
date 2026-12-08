#!/usr/bin/env node
process.on("uncaughtException", (error) => {
  console.error(`  ⊘ 脚本自身出错（不是产品问题）：${String(error).slice(0, 300)}`);
  process.exit(3);
});
import { readFileSync, writeFileSync } from "node:fs";

const SOURCE = "crates/yanshi-server/data/style-presets.json";
const TARGETS = ["crates/yanshi-http/assets/api-local.js"];
const BEGIN = "// <<P2_PRESET_RAW:begin>>";
const END = "// <<P2_PRESET_RAW:end>>";

const mode = process.argv.includes("--check") ? "check" : "write";
const json = readFileSync(SOURCE, "utf8");

const forbidden = [["反引号 `", /`/], ["模板插值 ${", /\$\{/], ["回车 \r", /\r/]];
for (const [label, pattern] of forbidden) {
  if (pattern.test(json)) {
    console.error(`✗ ${SOURCE} 含有 ${label} ⇒ 不能用 String.raw 内联（模板串会被截断）`);
    process.exit(1);
  }
}
const parsed = JSON.parse(json);
const jsonBytes = Buffer.byteLength(json, "utf8");
const block = `${BEGIN}\nconst P2_PRESET_RAW = String.raw\`${json}\`;\n${END}\n`;

let bad = 0;
for (const target of TARGETS) {
  const text = readFileSync(target, "utf8");
  const begin = text.indexOf(BEGIN);
  const end = text.indexOf(END);
  if (begin < 0 || end < 0 || end < begin) {
    if (mode === "check") {
      console.error(`✗ ${target} 里没有内联块标记（${BEGIN}）⇒ 预设库尚未嵌入`);
      bad += 1;
      continue;
    }
    writeFileSync(target, text.endsWith("\n") ? text + "\n" + block : text + "\n\n" + block);
    console.log(`✓ ${target}：追加内联块（${jsonBytes} 字节）`);
    continue;
  }
  const current = text.slice(begin, end + END.length + 1);
  if (mode === "check") {
    if (current === block) { console.log(`✓ ${target}：内联库与源文件逐字一致`); continue; }
    console.error(`✗ ${target}：内联库**落后于** ${SOURCE} ⇒ 跑 \`node scripts/gen-pwa-preset-library.mjs\` 再生成`);
    bad += 1;
    continue;
  }
  writeFileSync(target, text.slice(0, begin) + block + text.slice(end + END.length + 1));
  console.log(`✓ ${target}：内联库已刷新（${jsonBytes} 字节、${(parsed.presets || []).length} 套预设）`);
}
process.exit(bad ? 1 : 0);
