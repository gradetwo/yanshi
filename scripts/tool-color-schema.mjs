#!/usr/bin/env node
//
//
import { readFileSync, readdirSync } from "node:fs";

const SRC_DIR = "crates/yanshi-server/src";
const SRC = readdirSync(SRC_DIR)
  .filter((n) => /^tools.*\.rs$/.test(n))
  .sort()
  .map((n) => readFileSync(`${SRC_DIR}/${n}`, "utf8"))
  .join("\n");
if (SRC.length < 10000) {
  console.error("  ⊘ 不可判：tools*.rs 拼起来不到 10000 字节（枚举或读取坏了）");
  process.exit(3);
}
const text = SRC;  // SRC 已经是拼好的内容（第 1275 轮）
const re = /param!\(\s*"([a-z_0-9]+)"\s*,\s*([A-Za-z]+)\s*,\s*(true|false)\s*,\s*"((?:[^"\\]|\\.)*)"/g;
const all = [...text.matchAll(re)];
if (all.length === 0) {
  console.error("❌ 在 tools*.rs 里一处 param! 都没扫到 ⇒ 判据无法运行（**不是通过** ✗）");
  process.exit(1);
}
const hexNamed = all.filter((m) => /#(rrggbb|RRGGBB)/.test(m[4]));
const offences = hexNamed.filter((m) => m[2] === "Object");

let failed = false;
if (offences.length > 0) {
  console.error("  ✗ " + offences.length + " 处：描述承诺接受十六进制颜色，而 schema 声明为 Object ⇒ 调用方会被拒：");
  for (const m of offences) console.error('     - param!("' + m[1] + '", ' + m[2] + ', ' + m[3] + ', "… #rrggbb …") ⇒ 应改为 Any');
  console.error("  ⇒ 修法：**先读实现再决定改哪边** ✓ —— 实现接受字符串就改 schema ✓，否则改描述 ✓。");
  failed = true;
}
if (hexNamed.length === 0) {
  console.error("  ✗ 一处「描述里提到十六进制色」的 param! 都没扫到 ⇒ 判据成了空话（**不是通过** ✗）");
  failed = true;
}
console.log("  扫描：" + SRC + " ⇒ param! 共 " + all.length + " 处 ✓｜描述提到十六进制色 " + hexNamed.length + " 处 ✓");
if (!failed) console.log("  ✓ 凡描述承诺接受十六进制颜色的参数，其类型都不是 Object ⇒ 描述与 schema 一致");
process.exit(failed ? 1 : 0);
