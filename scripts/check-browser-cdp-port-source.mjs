#!/usr/bin/env node
//
//
//   ⇒ 同类写法在这一族里**反复出现过**（`browser-blend-modes`／`browser-fill-region`／
//
//   ② **端口变量**（`port`／`cdpPort`／`debugPort`／`rawPort`／`portArg`）的赋值里出现
// **⇒ 造这条守卫时我自己错了两次**（**「测量工具要先被测量」**✓ 同一族）：
import { readdirSync, readFileSync } from "node:fs";

const CDP = /127\.0\.0\.1:\$\{[^}]+\}\/json|\/devtools\/page|remote-debugging-port/;
const PORT_VAR = /^(const|let)\s+(port|cdpPort|debugPort|rawPort|portArg)\b/;
const hasDigitTest = (s) => s.includes(String.raw`/^\d+$/`) || s.includes("/^[0-9]+$/");

const failures = [];
const check = (ok, label, detail) => {
  if (!ok) {
    console.log(`  ✗ ${label}${detail ? `（${detail}）` : ""}`);
    failures.push(label);
  }
};

let files;
try {
  files = readdirSync("scripts").filter((f) => /^browser-.*\.mjs$/.test(f)).sort();
} catch {
  console.error("  ⊘ 判据前提不成立：读不到 scripts/（不是产品问题）");
  process.exit(3);
}
if (files.length === 0) {
  console.error("  ⊘ 判据前提不成立：scripts/ 下没有 browser-*.mjs（不是产品问题）");
  process.exit(3);
}

const noPortSource = [];
const bareArgv3 = [];
let usesCdp = 0;
for (const f of files) {
  const text = readFileSync(`scripts/${f}`, "utf8");
  if (!CDP.test(text)) continue;
  usesCdp += 1;
  // ① 端口来源合法（env ／ 自起浏览器 ／ 校验过的 argv[5]）
  const legal =
    /process\.env\.CDP_PORT/.test(text) ||
    /--remote-debugging-port/.test(text) ||
    (text.includes("process.argv[5]") && hasDigitTest(text));
  if (!legal) noPortSource.push(f);
  // ② 端口变量的赋值不许裸用 argv[3]
  const lines = text.split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i].trim();
    if (!PORT_VAR.test(line) || !/process\.argv\[3\]/.test(line)) continue;
    if (!hasDigitTest(lines.slice(i, i + 3).join("\n"))) bareArgv3.push(`${f}：${line.slice(0, 72)}`);
  }
}
if (usesCdp === 0) {
  console.error("  ⊘ 判据前提不成立：没有一条 browser-* 连 CDP（分母为空）");
  process.exit(3);
}

check(noPortSource.length === 0, "连 CDP 的判据都有合法端口来源（env CDP_PORT／自起浏览器／校验过的 argv[5]）", noPortSource.join("、"));
check(bareArgv3.length === 0, "端口变量的赋值没有裸用 argv[3]（那是服务端 base 的槽位，不是端口）", bareArgv3.join("｜"));

if (failures.length === 0) {
  console.log(`✓ browser-cdp-port-source：${files.length} 条 browser-* 里 ${usesCdp} 条连 CDP，端口来源都合法`);
} else {
  console.log(`✗ browser-cdp-port-source：${failures.length} 条不过`);
  process.exit(1);
}
