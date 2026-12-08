#!/usr/bin/env node

import { readFileSync, existsSync, mkdtempSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { trackTemp } from "./lib/temp-dirs.mjs";

const LAUNCHER = "scripts/package-release.sh";
const BINARY = "target/debug/yanshi-serve";

if (!existsSync(BINARY)) {
  console.error("❌ 发布启动脚本判据无法运行：找不到 " + BINARY + "（先跑 cargo build）");
  process.exit(1);
}

const src = readFileSync(LAUNCHER, "utf8").split("\n");
const start = src.findIndex((line) => line.includes('exec "$here/bin/yanshi-serve'));
if (start < 0) {
  console.error("❌ 发布启动脚本判据无法运行：在 " + LAUNCHER + " 里找不到 exec 行");
  process.exit(1);
}
{
  const execLine = src[start];
  const hasPlaceholder = execLine.includes("__BIN_SUFFIX__");
  const whole = src.join("\n");
  if (hasPlaceholder) {
    if (!/sed[^\n]*__BIN_SUFFIX__/.test(whole)) {
      console.error(
        "❌ 包内 yanshi.sh 的 exec 行带占位符 __BIN_SUFFIX__，但 scripts/package-release.sh 里找不到替换它的 sed",
      );
      process.exit(1);
    }
    if (/if \[ -n "\$\{bin_suffix\}" \][\s\S]{0,120}sed/.test(whole)) {
      console.error(
        "❌ 替换被 `if [ -n \"${bin_suffix}\" ]` 包着 ⇒ **后缀为空时不会替换** ✗" +
          "（Linux/macOS 上后缀就是空 ✓ ⇒ 包里会留下字面占位符 ⇒ 起来找不到二进制 ✗）",
      );
      process.exit(1);
    }
    if (!whole.includes("grep -q \"__BIN_SUFFIX__\"")) {
      console.error(
        "❌ 缺少「替换后不许再出现 __BIN_SUFFIX__」的自检 ⇒ 一旦替换失效，坏包会照样发出去 ✗",
      );
      process.exit(1);
    }
  }
}
let end = start;
while (end < src.length && !src[end].includes('"$@"')) end += 1;

const block = src.slice(start, end + 1).filter((line) => !line.trim().startsWith("#"));
const flags = new Set();
for (const line of block) for (const found of line.matchAll(/--[a-z][a-z0-9-]+/g)) flags.add(found[0]);

if (flags.size < 2) {
  console.error("❌ 发布启动脚本判据无法运行：只从 exec 块里读到 " + flags.size + " 个开关，疑似解析失败");
  process.exit(1);
}

const work = trackTemp(mkdtempSync(join(tmpdir(), "yanshi-launcher-")));
const valueFor = ["--bind", "127.0.0.1:0", "--root", work, "--doc", "boot"];

function runOnce(args) {
  const text = (() => {
    try {
      return String(execFileSync(BINARY, args.concat(valueFor), {
        encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 4000,
      }));
    } catch (err) {
      return String((err && (err.stderr || err.stdout)) || err.message || err);
    }
  })();
  const zh = text.match(/未知参数\s+(\S+)/);
  const en = text.match(/unexpected argument '?([^'\s]+)'?/i) || text.match(/unrecognized[^\n]*?'?([^'\s]+)'?/i);
  const token = (zh && zh[1]) || (en && en[1]) || null;
  return { text, rejectedToken: token };
}

function probe(flag) {
  const notes = [];
  for (const args of [[flag, "/tmp"], [flag]]) {
    const r = runOnce(args);
    const first = r.text.trim().split("\n").filter(Boolean)[0] || "(无输出)";
    if (!r.rejectedToken) return { accepted: true, message: "启动到运行期（开关被接受）" };
    if (r.rejectedToken !== flag) return { accepted: true, message: "被拒的是别的 token（" + r.rejectedToken + "）⇒ 本开关被接受" };
    notes.push(first);
  }
  return { accepted: false, message: notes[0] || "被拒" };
}

console.log("  启动脚本传的开关：" + [...flags].join(" "));
let bad = 0;
for (const flag of [...flags].sort()) {
  const verdict = probe(flag);
  if (verdict.accepted) console.log("  ✓ " + flag + " ⇒ " + verdict.message);
  else {
    bad += 1;
    console.error("  ✗ " + flag + " ⇒ 二进制不认识它：" + verdict.message);
  }
}
if (bad > 0) {
  console.error("❌ 发布启动脚本传了 " + bad + " 个二进制不认识的开关 ✗ ⇒ 打包后的 yanshi.sh 一跑就退出");
  process.exit(1);
}
console.log("✓ 发布启动脚本的开关全部被二进制接受（" + flags.size + " 个）");
