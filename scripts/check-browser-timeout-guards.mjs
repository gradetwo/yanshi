#!/usr/bin/env node
import { installJudgeTimeout } from "./lib/criteria-harness.mjs";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

export function judge(files) {
  const problems = [];
  const missing = [];
  const silent = [];
  const wrongCode = [];
  const WATCHDOG = /(?:^|\n)(?:const|let|var)\s+[A-Za-z_$][\w$]*\s*=\s*setTimeout\s*\(\s*\(\s*\)\s*=>\s*\{/;
  for (const { name, source } of files) {
    if (/installJudgeTimeout\s*\(/.test(source)
      && /from\s+"\.\/lib\/criteria-harness\.mjs"/.test(source)) continue;
    const match = source.match(WATCHDOG);
    if (!match) {
      missing.push(name);
      continue;
    }
    const body = source.slice(match.index, match.index + 1200);
    if (!body.includes("process.exit(3)")) wrongCode.push(name);
    if (!body.includes("不是产品")) silent.push(name);
  }
  if (missing.length > 0) problems.push("缺总超时守卫：" + missing.join("、"));
  if (silent.length > 0) problems.push("守卫退 3 却没自述「不是产品」：" + silent.join("、"));
  if (wrongCode.length > 0) problems.push("守卫没退 3（会冒充产品失败）：" + wrongCode.join("、"));
  return problems;
}

const selfTest = process.argv.includes("--self-test");
if (selfTest) {
  const good = `
import { installJudgeTimeout } from "./lib/criteria-harness.mjs";
installJudgeTimeout(90000);
`;
  const relaxed = good.replace("\n__judgeTimeout", "");
  const noGuard = "const x = 1;\n";
  const silentGuard = `
const guard = setTimeout(() => {
  process.exit(3);
}, 90000);
`;
  const wrongExit = `
const guard = setTimeout(() => {
  console.error("不是产品问题吗");
  process.exit(1);
}, 90000);
`;
  const cases = [
    ["正例（守卫在、退 3、有自述）", [{ name: "ok.mjs", source: good }], []],
    ["正例（任意变量名、无 unref）", [{ name: "relaxed.mjs", source: relaxed }], []],
    ["变异①没有守卫", [{ name: "none.mjs", source: noGuard }], ["缺总超时守卫"]],
    ["变异②退 3 但不说「不是产品」", [{ name: "silent.mjs", source: silentGuard }], ["没自述"]],
    ["变异③退 1 冒充产品失败", [{ name: "wrong.mjs", source: wrongExit }], ["没退 3"]],
  ];
  let bad = 0;
  for (const [name, files, want] of cases) {
    const got = judge(files);
    const ok = want.length === 0 ? got.length === 0 : want.every((w) => got.some((g) => g.includes(w)));
    if (!ok) {
      bad += 1;
      console.log(`  ✗ 自测：${name}｜期望 ${JSON.stringify(want)}｜实测 ${JSON.stringify(got)}`);
    } else {
      console.log(`  ✓ 自测：${name}`);
    }
  }
  process.exit(bad === 0 ? 0 : 1);
}

let names;
try {
  names = readdirSync(join(ROOT, "scripts"))
    .filter((f) => /^browser-.*\.mjs$/.test(f))
    .sort();
} catch (error) {
  console.error(`  ⊘ 不可判：读不到 scripts/（${error.message}）（不是产品问题）`);
  process.exit(3);
}
if (names.length === 0) {
  console.error("  ⊘ 不可判：scripts/ 下没有 browser-*.mjs（不是产品问题）");
  process.exit(3);
}
const files = names.map((name) => ({
  name,
  source: readFileSync(join(ROOT, "scripts", name), "utf8"),
}));
const problems = judge(files);
if (problems.length > 0) {
  console.error(`✗ 浏览器判据的总超时守卫不齐（${problems.length} 条）：`);
  for (const problem of problems) console.error(`   - ${problem}`);
  process.exit(1);
}
console.log(`✓ ${names.length} 条 browser-* 都有总超时守卫（退 3 且自述不是产品问题）`);
