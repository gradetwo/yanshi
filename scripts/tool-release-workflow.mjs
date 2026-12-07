#!/usr/bin/env node
//
//
//
import { readFileSync, existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const wfRel = ".github/workflows/release.yml";
const wf = join(root, wfRel);
const failures = [];

if (!existsSync(wf)) {
  failures.push(`${wfRel} 不存在 ⇒ tag 与手工触发都没有落点`);
} else {
  const text = readFileSync(wf, "utf8");
  if (!/^\s{2}push:/m.test(text) || !/^\s{4}tags:/m.test(text)) {
    failures.push(`${wfRel} 的触发里没有 tag（缺 push.tags）⇒ 打 tag 不会发版`);
  }
  if (!/workflow_dispatch:/.test(text)) {
    failures.push(`${wfRel} 的触发里没有 workflow_dispatch ⇒ 手工发不了版`);
  }
  if (!/v\*"|'v\*'/.test(text)) {
    failures.push(`${wfRel} 的 tag 过滤器里没有 v* ⇒ 约定与 tag 名不一致`);
  }
  if (!/package-release\.sh/.test(text)) {
    failures.push(`${wfRel} 没有调用 scripts/package-release.sh ⇒ 不是真实的打包入口`);
  }
  for (const m of text.matchAll(/(scripts\/[A-Za-z0-9._-]+\.(?:sh|mjs))/g)) {
    const rel = m[1];
    if (!existsSync(join(root, rel))) failures.push(`${wfRel} 引用了不存在的脚本：${rel}`);
  }
  if (!/SHA256SUMS/.test(text)) {
    failures.push(`${wfRel} 没有处理 SHA256SUMS ⇒ 校验和可能不随包发布`);
  }
}

if (failures.length > 0) {
  console.error(`❌ 发布工作流判据红：${failures.length} 条`);
  for (const f of failures) console.error(`   ${f}`);
  process.exit(1);
}
console.log("✓ 发布工作流：两种触发都在、入口真实、校验和随包 ✓");
